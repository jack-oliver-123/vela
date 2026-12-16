use crate::{bridge::Endpoint, PromptDispatchResult};
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    ffi::{c_void, CStr},
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path,
    ptr::null_mut,
    sync::Arc,
    time::Duration,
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

async fn handle(mut pipe: NamedPipeServer, endpoint: watch::Receiver<Arc<Endpoint>>) -> Result<()> {
    let request: Request = read_frame(&mut pipe).await?;
    let core = endpoint.borrow().clone();
    let response: Response = tokio::task::spawn_blocking(move || {
        core.prompt_from_mcp(&request.task, &request.text)
            .map_err(|error| format!("{error:#}"))
    })
    .await?;
    write_frame(pipe, &response).await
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
                tokio::spawn(async move {
                    if let Err(error) = handle(pipe, endpoint).await {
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

pub(crate) fn send(home: &Path, task: &str, text: &str) -> Result<PromptDispatchResult> {
    let name = pipe_name(home)?;
    let request = Request {
        task: task.into(),
        text: text.into(),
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
            read_frame::<Response>(pipe)
                .await?
                .map_err(anyhow::Error::msg)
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
