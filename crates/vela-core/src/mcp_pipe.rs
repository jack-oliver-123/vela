use crate::{bridge::Endpoint, PromptDispatchResult};
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    ffi::{c_void, CStr},
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path,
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
    Foundation::{LocalFree, ERROR_PIPE_BUSY},
    Security::{
        Authorization::{
            ConvertSidToStringSidA, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, TOKEN_QUERY,
        TOKEN_USER,
    },
    Storage::FileSystem::{SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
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

fn pipe_name(home: &Path) -> Result<String> {
    let path = home.canonicalize()?;
    let digest = Sha256::digest(path.as_os_str().as_encoded_bytes());
    Ok(format!(
        r"\\.\pipe\vela-mcp-{}",
        &format!("{digest:x}")[..16]
    ))
}

struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

fn user_sddl() -> Result<String> {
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
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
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
        let user = CStr::from_ptr(sid.cast()).to_str()?;
        Ok(format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{user})"))
    }
}

fn instance(name: &str, sddl: &[u16], first: bool) -> Result<NamedPipeServer> {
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
        let _descriptor = LocalMemory(descriptor);
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        Ok(ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, std::ptr::from_mut(&mut attrs).cast())?)
    }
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

async fn dispatch(
    endpoint: &watch::Receiver<Arc<Endpoint>>,
    request: &Request,
) -> Response {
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

pub struct Server {
    _runtime: Runtime,
    endpoint: watch::Sender<Arc<Endpoint>>,
}

impl Server {
    pub fn start(home: &Path, endpoint: Arc<Endpoint>) -> Result<Self> {
        let name = pipe_name(home)?;
        let sddl: Vec<_> = user_sddl()?.encode_utf16().chain([0]).collect();
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        let mut listener = {
            let _guard = runtime.enter();
            instance(&name, &sddl, true)?
        };
        let (endpoint, current) = watch::channel(endpoint);
        let dedupe: Dedupe = Arc::new(Mutex::new(HashMap::new()));
        runtime.spawn(async move {
            loop {
                if let Err(error) = listener.connect().await {
                    eprintln!("MCP 管道连接失败：{error}");
                    break;
                }
                let next = match instance(&name, &sddl, false) {
                    Ok(next) => next,
                    Err(error) => {
                        eprintln!("MCP 管道监听失败：{error:#}");
                        break;
                    }
                };
                let pipe = std::mem::replace(&mut listener, next);
                let endpoint = current.clone();
                let dedupe = dedupe.clone();
                tokio::spawn(async move {
                    if let Err(error) = handle(pipe, endpoint, dedupe).await {
                        eprintln!("MCP 管道通信失败：{error:#}");
                    }
                });
            }
        });
        Ok(Self {
            _runtime: runtime,
            endpoint,
        })
    }

    pub fn switch(&self, endpoint: Arc<Endpoint>) {
        self.endpoint.send_replace(endpoint);
    }
}

pub(crate) fn send(
    home: &Path,
    task: &str,
    text: &str,
    key: &str,
) -> Result<PromptDispatchResult> {
    let name = pipe_name(home)?;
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
                            bail!("请先启动 Vela 桌面端")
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
        let name = pipe_name(home.path())?;
        assert_eq!(name, pipe_name(&home.path().join("."))?);
        let suffix = name.strip_prefix(r"\\.\pipe\vela-mcp-").unwrap();
        assert_eq!(suffix.len(), 16);
        assert!(suffix.bytes().all(|byte| byte.is_ascii_hexdigit()));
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
    fn dedupe_replays_same_key_and_rejects_conflicting_reuse() {
        let dedupe: Dedupe = Arc::new(Mutex::new(HashMap::new()));
        assert!(matches!(claim(&dedupe, "k1", "d1"), Claim::Fresh));
        assert!(matches!(claim(&dedupe, "k1", "d1"), Claim::InFlight));
        assert!(matches!(claim(&dedupe, "k1", "d2"), Claim::Conflict));
        complete(
            &dedupe,
            "k1",
            "d1".into(),
            &Ok(PromptDispatchResult::Dispatched {
                turn: "t1".into(),
            }),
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
