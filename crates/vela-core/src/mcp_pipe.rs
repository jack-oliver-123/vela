use crate::{bridge::Endpoint, PromptDispatchResult};
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    ffi::{c_void, CStr, OsStr},
    fs,
    io::{self, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions},
    runtime::{Builder, Runtime},
    sync::watch,
    time::timeout,
};
use windows_sys::Win32::{
    Foundation::{LocalFree, ERROR_PIPE_BUSY, GENERIC_WRITE, INVALID_HANDLE_VALUE},
    Security::{
        Authorization::{
            ConvertSidToStringSidA, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, TOKEN_QUERY,
        TOKEN_USER,
    },
    Storage::FileSystem::{
        CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, SECURITY_IDENTIFICATION,
        SECURITY_SQOS_PRESENT,
    },
    System::{
        Pipes::GetNamedPipeServerProcessId,
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};

const LIMIT: usize = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(8);

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    task: String,
    text: String,
    /// 幂等键（issue #100）：客户端超时后以同一键重试，服务端返回首次结果，
    /// 不重复派发。旧客户端不带键时不去重。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
}

/// 已完成结果保留时长与上限：足够覆盖超时重试，又不无限增长。
const DEDUPE_TTL: Duration = Duration::from_secs(3600);
const DEDUPE_MAX: usize = 1024;

enum DedupeEntry {
    InFlight(String),
    Done(String, Response, Instant),
}

type Dedupe = Arc<Mutex<HashMap<String, DedupeEntry>>>;

enum Claim {
    /// 首次见到该键，调用方负责派发并回填结果。
    Fresh,
    /// 同键同内容已完成，返回首次结果。
    Replay(Response),
    /// 同键同内容仍在处理，结果未知，稍后以同一键重试。
    InFlight,
    /// 同键不同内容，拒绝。
    Conflict,
}

fn request_digest(request: &Request) -> String {
    let mut hasher = Sha256::new();
    hasher.update(request.task.as_bytes());
    hasher.update([0]);
    hasher.update(request.text.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn claim(dedupe: &Dedupe, key: &str, digest: &str) -> Claim {
    let mut map = dedupe.lock().unwrap_or_else(|error| error.into_inner());
    let now = Instant::now();
    map.retain(|_, entry| match entry {
        DedupeEntry::Done(_, _, at) => now.duration_since(*at) < DEDUPE_TTL,
        DedupeEntry::InFlight(_) => true,
    });
    match map.get(key) {
        Some(DedupeEntry::Done(seen, response, _)) if seen == digest => {
            Claim::Replay(response.clone())
        }
        Some(DedupeEntry::InFlight(seen)) if seen == digest => Claim::InFlight,
        Some(_) => Claim::Conflict,
        None => {
            if map.len() >= DEDUPE_MAX {
                // 只淘汰最旧的已完成项；在途项不淘汰，否则会重复派发。
                if let Some(oldest) = map
                    .iter()
                    .filter_map(|(key, entry)| match entry {
                        DedupeEntry::Done(_, _, at) => Some((key.clone(), *at)),
                        DedupeEntry::InFlight(_) => None,
                    })
                    .min_by_key(|(_, at)| *at)
                    .map(|(key, _)| key)
                {
                    map.remove(&oldest);
                }
            }
            map.insert(key.to_owned(), DedupeEntry::InFlight(digest.to_owned()));
            Claim::Fresh
        }
    }
}

fn complete(dedupe: &Dedupe, key: &str, digest: String, response: &Response) {
    let mut map = dedupe.lock().unwrap_or_else(|error| error.into_inner());
    map.insert(
        key.to_owned(),
        DedupeEntry::Done(digest, response.clone(), Instant::now()),
    );
}

type Response = Result<PromptDispatchResult, String>;

/// 管道名随机成分的传递文件（位于 VELA_HOME 内，服务端以仅当前用户可读的
/// DACL 创建）。没有它，本地进程可按 home 路径预测管道名并预占截获
/// prompt（issue #118）。
const NONCE_FILE: &str = "mcp-pipe.nonce";

fn pipe_name(home: &Path, nonce: &str) -> Result<String> {
    let path = home.canonicalize()?;
    let digest = Sha256::digest(path.as_os_str().as_encoded_bytes());
    Ok(format!(
        r"\\.\pipe\vela-mcp-{}-{nonce}",
        &format!("{digest:x}")[..16]
    ))
}

fn valid_nonce(nonce: &str) -> bool {
    nonce.len() == 32 && nonce.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn read_nonce(home: &Path) -> Result<String> {
    let path = crate::workspace::safe_path(home, NONCE_FILE)?;
    let nonce = fs::read_to_string(path)?;
    let nonce = nonce.trim().to_owned();
    ensure!(valid_nonce(&nonce), "管道随机成分文件内容无效");
    Ok(nonce)
}

struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

fn token_user_sid(process: *mut c_void) -> Result<String> {
    #[repr(C)]
    struct TokenBuffer {
        user: TOKEN_USER,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    let mut token = null_mut();
    let mut buffer = std::mem::MaybeUninit::<TokenBuffer>::uninit();
    let mut size = 0;
    let mut sid = null_mut();
    unsafe {
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let _token = OwnedHandle::from_raw_handle(token);
        if GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of::<TokenBuffer>() as u32,
            &mut size,
        ) == 0
            || ConvertSidToStringSidA((*buffer.as_ptr()).user.User.Sid, &mut sid) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        let _sid = LocalMemory(sid.cast());
        Ok(CStr::from_ptr(sid.cast()).to_str()?.to_owned())
    }
}

fn user_sddl() -> Result<String> {
    let user = token_user_sid(unsafe { GetCurrentProcess() })?;
    Ok(format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{user})"))
}

fn security_attributes(sddl: &[u16]) -> Result<(LocalMemory, SECURITY_ATTRIBUTES)> {
    let mut descriptor = null_mut();
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        Ok((LocalMemory(descriptor), attrs))
    }
}

fn instance(name: &str, sddl: &[u16], first: bool) -> Result<NamedPipeServer> {
    let (_descriptor, mut attrs) = security_attributes(sddl)?;
    Ok(unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, std::ptr::from_mut(&mut attrs).cast())?
    })
}

/// 发布本次启动的管道随机成分：先删残留再以 CREATE_NEW + 用户 DACL 创建，
/// 避免沿用预置文件的宽松 DACL 或跟随链接。返回的句柄须由服务端持有到
/// 退出——共享模式只放行读，第二个服务端删/写都会被共享冲突拒绝，
/// 借此保留单实例语义；客户端则可正常读取。
fn publish_nonce(home: &Path, nonce: &str, sddl: &[u16]) -> Result<(PathBuf, fs::File)> {
    let path = crate::workspace::safe_path(home, NONCE_FILE)?;
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).context("已有 Vela 桌面端在运行，或管道随机成分文件不可用")
        }
    }
    let (_descriptor, attrs) = security_attributes(sddl)?;
    let wide: Vec<u16> = OsStr::new(&path).encode_wide().chain([0]).collect();
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_WRITE,
            FILE_SHARE_READ,
            &attrs,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    ensure!(
        handle != INVALID_HANDLE_VALUE,
        "创建管道随机成分文件失败：{}",
        io::Error::last_os_error()
    );
    let mut file = unsafe { fs::File::from_raw_handle(handle) };
    file.write_all(nonce.as_bytes())?;
    file.flush()?;
    Ok((path, file))
}

fn ensure_same_user(server_sid: &str, own_sid: &str) -> Result<()> {
    ensure!(
        server_sid == own_sid,
        "管道服务端不属于当前用户，拒绝发送指令（管道可能被其他进程预占）"
    );
    Ok(())
}

/// 发送 prompt 前校验管道服务端进程属于当前用户（issue #118）：管道名
/// 随机成分只防预测预占，这里再挡住随机成分泄漏或被猜中时的冒充。
/// 无法确认身份时失败关闭，不写出任何指令内容。
fn verify_server_identity(pipe: &impl AsRawHandle) -> Result<()> {
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 || pid == 0 {
        return Err(io::Error::last_os_error()).context("无法确认管道服务端进程，拒绝发送指令");
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    ensure!(
        !process.is_null(),
        "无法打开管道服务端进程确认身份，拒绝发送指令：{}",
        io::Error::last_os_error()
    );
    let _process = unsafe { OwnedHandle::from_raw_handle(process) };
    let server_sid = token_user_sid(process).context("无法读取管道服务端用户，拒绝发送指令")?;
    let own_sid = token_user_sid(unsafe { GetCurrentProcess() })?;
    ensure_same_user(&server_sid, &own_sid)
}

async fn read_frame<T: serde::de::DeserializeOwned>(pipe: impl AsyncRead + Unpin) -> Result<T> {
    let mut bytes = Vec::new();
    let mut reader = BufReader::new(pipe).take((LIMIT + 1) as u64);
    timeout(TIMEOUT, reader.read_until(b'\n', &mut bytes)).await??;
    ensure!(bytes.pop() == Some(b'\n'), "管道帧不完整或超过 1 MiB");
    Ok(serde_json::from_slice(&bytes)?)
}

async fn write_frame(
    mut pipe: impl AsyncWrite + Unpin,
    data: &impl serde::Serialize,
) -> Result<()> {
    let mut bytes = serde_json::to_vec(data)?;
    ensure!(bytes.len() <= LIMIT, "管道帧超过 1 MiB");
    bytes.push(b'\n');
    timeout(TIMEOUT, pipe.write_all(&bytes)).await??;
    Ok(())
}

async fn handle(
    mut pipe: NamedPipeServer,
    endpoint: watch::Receiver<Arc<Endpoint>>,
    dedupe: Dedupe,
) -> Result<()> {
    let request: Request = read_frame(&mut pipe).await?;
    let digest = request_digest(&request);
    let response: Response = match &request.key {
        Some(key) => match claim(&dedupe, key, &digest) {
            Claim::Replay(response) => response,
            Claim::InFlight => Err(
                "相同 idempotencyKey 正在处理中，结果未知；请稍后以同一键重试确认，不要换键重复发送"
                    .into(),
            ),
            Claim::Conflict => {
                Err("idempotencyKey 已用于不同的任务或指令内容，拒绝复用".into())
            }
            Claim::Fresh => {
                let response = dispatch(&endpoint, &request).await;
                complete(&dedupe, key, digest, &response);
                response
            }
        },
        None => dispatch(&endpoint, &request).await,
    };
    write_frame(pipe, &response).await
}

async fn dispatch(endpoint: &watch::Receiver<Arc<Endpoint>>, request: &Request) -> Response {
    let core = endpoint.borrow().clone();
    let task = request.task.clone();
    let text = request.text.clone();
    // spawn_blocking 无超时且不可取消：客户端超时不代表未派发（issue #100），
    // 靠幂等键去重与「结果未知」语义兜底，而不是假装失败。
    match tokio::task::spawn_blocking(move || {
        core.prompt_from_mcp(&task, &text)
            .map_err(|error| format!("{error:#}"))
    })
    .await
    {
        Ok(response) => response,
        Err(error) => Err(format!("派发任务异常：{error}")),
    }
}

/// 监听健康状态（issue #142）：监听循环失败不再静默退出，而是记录
/// 连续失败次数与最近错误并退避重建；桌面端经设置页的 mcpError
/// 暴露该状态，恢复后自动清除。
#[derive(Default)]
struct ListenerHealth {
    failures: u32,
    last_error: Option<String>,
}

type SharedHealth = Arc<Mutex<ListenerHealth>>;

/// 监听重建退避：100ms 起翻倍，封顶 5 秒，避免故障时忙重试，
/// 又能在瞬时故障后尽快恢复。
fn retry_delay(failures: u32) -> Duration {
    let shift = failures.saturating_sub(1).min(6);
    Duration::from_millis(100u64 << shift).min(Duration::from_secs(5))
}

fn note_failure(health: &SharedHealth, error: String) -> u32 {
    let mut health = health.lock().unwrap_or_else(|error| error.into_inner());
    health.failures = health.failures.saturating_add(1);
    health.last_error = Some(error);
    health.failures
}

fn note_recovery(health: &SharedHealth) {
    let mut health = health.lock().unwrap_or_else(|error| error.into_inner());
    health.failures = 0;
    health.last_error = None;
}

fn health_error(health: &SharedHealth) -> Option<String> {
    let health = health.lock().unwrap_or_else(|error| error.into_inner());
    if health.failures == 0 {
        return None;
    }
    Some(format!(
        "管道监听中断（连续失败 {} 次，正在自动重建）：{}",
        health.failures,
        health.last_error.as_deref().unwrap_or("未知错误")
    ))
}

pub struct Server {
    _runtime: Runtime,
    endpoint: watch::Sender<Arc<Endpoint>>,
    nonce_file: PathBuf,
    nonce: String,
    nonce_handle: Option<fs::File>,
    health: SharedHealth,
}

impl Drop for Server {
    fn drop(&mut self) {
        // 先关句柄再删文件；只删自己发布的那份，不动后来实例的。
        drop(self.nonce_handle.take());
        if fs::read_to_string(&self.nonce_file).is_ok_and(|contents| contents.trim() == self.nonce)
        {
            let _ = fs::remove_file(&self.nonce_file);
        }
    }
}

impl Server {
    pub fn start(home: &Path, endpoint: Arc<Endpoint>) -> Result<Self> {
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let name = pipe_name(home, &nonce)?;
        let sddl: Vec<_> = user_sddl()?.encode_utf16().chain([0]).collect();
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        let listener = {
            let _guard = runtime.enter();
            instance(&name, &sddl, true)?
        };
        // 管道已监听后再发布随机成分，客户端读到即可连接；发布失败
        // （如已有实例持有）则整体启动失败，不留可预测的旧管道名。
        let (nonce_file, nonce_handle) = publish_nonce(home, &nonce, &sddl)?;
        let (endpoint, current) = watch::channel(endpoint);
        let dedupe: Dedupe = Arc::new(Mutex::new(HashMap::new()));
        let health: SharedHealth = Arc::new(Mutex::new(ListenerHealth::default()));
        let listener_health = health.clone();
        runtime.spawn(async move {
            // 监听失败不退出（issue #142）：记录健康状态后退避重建，
            // 否则随机成分文件还在、管道已死，客户端只会误报
            // 「请先启动桌面端」，且 GUI 下 eprintln 无人可见。
            let mut listener = Some(listener);
            loop {
                let Some(mut pipe) = listener.take() else {
                    match instance(&name, &sddl, false) {
                        Ok(next) => {
                            listener = Some(next);
                            if health_error(&listener_health).is_some() {
                                note_recovery(&listener_health);
                                eprintln!("MCP 管道监听已恢复");
                            }
                        }
                        Err(error) => {
                            let failures =
                                note_failure(&listener_health, format!("{error:#}"));
                            if failures == 1 {
                                eprintln!("MCP 管道监听失败，退避重建中：{error:#}");
                            }
                            tokio::time::sleep(retry_delay(failures)).await;
                        }
                    }
                    continue;
                };
                match pipe.connect().await {
                    Ok(()) => {
                        // 先建下一监听实例再处理已连接客户端；创建失败
                        // 也不丢弃本次连接，记健康状态后由循环重建监听。
                        match instance(&name, &sddl, false) {
                            Ok(next) => listener = Some(next),
                            Err(error) => {
                                let failures =
                                    note_failure(&listener_health, format!("{error:#}"));
                                if failures == 1 {
                                    eprintln!("MCP 管道监听失败，退避重建中：{error:#}");
                                }
                            }
                        }
                        let endpoint = current.clone();
                        let dedupe = dedupe.clone();
                        tokio::spawn(async move {
                            if let Err(error) = handle(pipe, endpoint, dedupe).await {
                                eprintln!("MCP 管道通信失败：{error:#}");
                            }
                        });
                    }
                    Err(error) => {
                        let failures = note_failure(&listener_health, error.to_string());
                        if failures == 1 {
                            eprintln!("MCP 管道连接失败，退避重建中：{error}");
                        }
                        drop(pipe);
                        tokio::time::sleep(retry_delay(failures)).await;
                    }
                }
            }
        });
        Ok(Self {
            _runtime: runtime,
            endpoint,
            nonce_file,
            nonce,
            nonce_handle: Some(nonce_handle),
            health,
        })
    }

    pub fn switch(&self, endpoint: Arc<Endpoint>) {
        self.endpoint.send_replace(endpoint);
    }

    /// 监听中断且尚未恢复时返回可展示的错误（issue #142），
    /// 供桌面端设置页的 mcpError 暴露；监听正常时为 None。
    pub fn health_error(&self) -> Option<String> {
        health_error(&self.health)
    }
}

pub(crate) fn send(home: &Path, task: &str, text: &str, key: &str) -> Result<PromptDispatchResult> {
    // 随机成分缺失/无效说明桌面端未运行（或为旧版），不回退可预测管道名。
    let nonce = read_nonce(home).map_err(|_| anyhow::anyhow!("请先启动 Vela 桌面端"))?;
    let name = pipe_name(home, &nonce)?;
    let request = Request {
        task: task.into(),
        text: text.into(),
        key: Some(key.into()),
    };
    Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut pipe = timeout(TIMEOUT, async {
                loop {
                    match ClientOptions::new()
                        .security_qos_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
                        .open(&name)
                    {
                        Ok(pipe) => return Ok(pipe),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {
                            // 随机成分在但管道不在：桌面端未运行（残留文件），
                            // 或监听已失效（issue #142），不要只误报前者。
                            bail!(
                                "无法连接 Vela 桌面端 MCP 管道：桌面端未运行，或写入通道监听已失效（可在桌面端设置页查看 MCP 通道状态，必要时重启桌面端）"
                            )
                        }
                        Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                        Err(error) => return Err(anyhow::Error::from(error)),
                    }
                }
            })
            .await
            .context("连接 Vela 桌面端超时")??;
            verify_server_identity(&pipe)?;
            write_frame(&mut pipe, &request).await?;
            // 请求已写出后超时：服务端可能已派发，结果未知而非失败（issue #100）。
            let response = read_frame::<Response>(pipe).await.map_err(|error| {
                if error
                    .downcast_ref::<tokio::time::error::Elapsed>()
                    .is_some()
                {
                    anyhow::anyhow!(
                        "等待桌面端响应超时，结果未知（可能已派发）；请以同一 idempotencyKey={} 重试确认，不要换键重复发送",
                        request.key.as_deref().unwrap_or_default()
                    )
                } else {
                    error
                }
            })?;
            response.map_err(anyhow::Error::msg)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Security::{
        Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT},
        DACL_SECURITY_INFORMATION,
    };

    #[tokio::test]
    async fn pipe_has_three_restricted_aces_and_canonical_name() -> Result<()> {
        let home = tempfile::tempdir()?;
        let nonce = "0123456789abcdef0123456789abcdef";
        let name = pipe_name(home.path(), nonce)?;
        assert_eq!(name, pipe_name(&home.path().join("."), nonce)?);
        let suffix = name.strip_prefix(r"\\.\pipe\vela-mcp-").unwrap();
        assert_eq!(suffix.len(), 16 + 1 + 32);
        assert!(suffix.ends_with(nonce));
        assert!(suffix[..16].bytes().all(|byte| byte.is_ascii_hexdigit()));
        // 随机成分不同则管道名不同，无法只按 home 路径预测。
        assert_ne!(
            name,
            pipe_name(home.path(), "fedcba9876543210fedcba9876543210")?
        );
        let sddl = user_sddl()?;
        assert!(sddl.starts_with("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;S-1-"));
        let wide = sddl.encode_utf16().chain([0]).collect::<Vec<_>>();
        let listener = instance(&name, &wide, true)?;
        let mut acl = null_mut();
        let mut descriptor = null_mut();
        unsafe {
            assert_eq!(
                GetSecurityInfo(
                    listener.as_raw_handle(),
                    SE_KERNEL_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    &mut acl,
                    null_mut(),
                    &mut descriptor,
                ),
                0
            );
            let _descriptor = LocalMemory(descriptor);
            assert!(!acl.is_null());
            assert_eq!((*acl).AceCount, 3);
        }
        Ok(())
    }

    #[test]
    fn nonce_publish_read_roundtrip_and_single_instance() -> Result<()> {
        let home = tempfile::tempdir()?;
        let sddl: Vec<_> = user_sddl()?.encode_utf16().chain([0]).collect();
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let (_path, handle) = publish_nonce(home.path(), &nonce, &sddl)?;
        assert_eq!(read_nonce(home.path())?, nonce);
        // 句柄持有期间第二个发布者被共享冲突拒绝（单实例语义）。
        let other = uuid::Uuid::new_v4().simple().to_string();
        assert!(publish_nonce(home.path(), &other, &sddl).is_err());
        assert_eq!(read_nonce(home.path())?, nonce);
        drop(handle);
        // 残留文件可被下一次启动替换；内容无效时读取拒绝。
        let (_path, handle) = publish_nonce(home.path(), &other, &sddl)?;
        assert_eq!(read_nonce(home.path())?, other);
        drop(handle);
        fs::write(home.path().join(NONCE_FILE), "not-a-nonce")?;
        assert!(read_nonce(home.path()).is_err());
        assert!(!valid_nonce(""));
        assert!(!valid_nonce(&"g".repeat(32)));
        Ok(())
    }

    #[tokio::test]
    async fn verify_server_identity_accepts_own_pipe() -> Result<()> {
        let home = tempfile::tempdir()?;
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let name = pipe_name(home.path(), &nonce)?;
        let sddl: Vec<_> = user_sddl()?.encode_utf16().chain([0]).collect();
        let server = instance(&name, &sddl, true)?;
        let accepted = tokio::spawn(async move {
            server.connect().await?;
            // 保持连接直到客户端校验完成。
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok::<_, io::Error>(())
        });
        let mut client = None;
        for _ in 0..100 {
            match ClientOptions::new().open(&name) {
                Ok(pipe) => {
                    client = Some(pipe);
                    break;
                }
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(error) => return Err(error.into()),
            }
        }
        let client = client.context("连接自有管道超时")?;
        verify_server_identity(&client)?;
        drop(client);
        accepted.abort();
        // SID 不一致必须拒绝。
        assert!(ensure_same_user("S-1-5-21-1", "S-1-5-21-2").is_err());
        assert!(ensure_same_user("S-1-5-21-1", "S-1-5-21-1").is_ok());
        Ok(())
    }

    #[test]
    fn dedupe_replays_same_key_and_rejects_conflicting_reuse() {
        let dedupe: Dedupe = Arc::new(Mutex::new(HashMap::new()));
        assert!(matches!(claim(&dedupe, "k1", "d1"), Claim::Fresh));
        assert!(matches!(claim(&dedupe, "k1", "d1"), Claim::InFlight));
        assert!(matches!(claim(&dedupe, "k1", "d2"), Claim::Conflict));
        complete(
            &dedupe,
            "k1",
            "d1".into(),
            &Ok(PromptDispatchResult::Dispatched { turn: "t1".into() }),
        );
        match claim(&dedupe, "k1", "d1") {
            Claim::Replay(Ok(PromptDispatchResult::Dispatched { turn })) => {
                assert_eq!(turn, "t1");
            }
            _ => panic!("同键同内容应回放首次结果"),
        }
        assert!(matches!(claim(&dedupe, "k1", "d2"), Claim::Conflict));
        assert!(matches!(claim(&dedupe, "k2", "d1"), Claim::Fresh));
    }

    #[test]
    fn listener_health_records_failures_and_recovers() {
        let health: SharedHealth = Arc::new(Mutex::new(ListenerHealth::default()));
        assert_eq!(health_error(&health), None);
        assert_eq!(note_failure(&health, "创建实例失败".into()), 1);
        assert_eq!(note_failure(&health, "连接失败".into()), 2);
        let error = health_error(&health).unwrap();
        assert!(error.contains("连续失败 2 次"), "{error}");
        assert!(error.contains("连接失败"), "{error}");
        note_recovery(&health);
        assert_eq!(health_error(&health), None);
        // 退避翻倍且封顶，不忙重试也不无限拉长恢复时间。
        assert_eq!(retry_delay(1), Duration::from_millis(100));
        assert_eq!(retry_delay(2), Duration::from_millis(200));
        assert_eq!(retry_delay(6), Duration::from_millis(3200));
        assert_eq!(retry_delay(7), Duration::from_secs(5));
        assert_eq!(retry_delay(u32::MAX), Duration::from_secs(5));
    }

    #[tokio::test]
    async fn frame_is_bounded_utf8_json_terminated_by_newline() -> Result<()> {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &"首行\n次行").await?;
        assert_eq!(read_frame::<String>(&bytes[..]).await?, "首行\n次行");
        assert!(read_frame::<String>(&b"\"\xff\"\n"[..]).await.is_err());
        assert!(read_frame::<String>(&b"\"unfinished\""[..]).await.is_err());
        bytes.clear();
        write_frame(&mut bytes, &"a".repeat(LIMIT - 2)).await?;
        assert_eq!(bytes.len(), LIMIT + 1);
        assert!(read_frame::<String>(&bytes[..]).await.is_ok());
        bytes.insert(1, b'a');
        assert!(read_frame::<String>(&bytes[..]).await.is_err());
        assert!(write_frame(io::Cursor::new(Vec::new()), &"a".repeat(LIMIT))
            .await
            .is_err());
        Ok(())
    }
}
