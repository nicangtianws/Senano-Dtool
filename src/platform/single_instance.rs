//! 单实例互斥与第二实例激活（设计文档 4.8 / 5.1 节）。
//!
//! 首实例持有命名互斥体并监听命名事件；第二实例检测到互斥体已存在时，
//! 触发事件唤醒首实例主界面后自行退出。

use std::thread::JoinHandle;

use anyhow::{Context as _, Result};
use smol::channel::Sender;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE, SetLastError,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, ReleaseMutex, SetEvent, WaitForSingleObject, INFINITE,
};

/// 进程级单实例互斥体。持有即表示本进程为唯一实例，进程退出时自动释放。
pub struct SingleInstance {
    handle: HANDLE,
}

impl SingleInstance {
    /// 尝试获取命名互斥体。
    ///
    /// - `Ok(Some(..))`：获取成功，本进程为唯一实例；
    /// - `Ok(None)`：已有实例在运行。
    pub fn acquire(name: &str) -> Result<Option<Self>> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // CreateMutexW 成功但未创建新对象时会设置 ERROR_ALREADY_EXISTS；
        // 若不清零 last error，之前调用遗留的 183 会被误判为“已有实例”。
        unsafe { SetLastError(ERROR_SUCCESS) };
        let handle = unsafe {
            CreateMutexW(None, false, windows::core::PCWSTR(wide.as_ptr()))
                .context("创建单实例互斥体失败")?
        };
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // 互斥体已存在：关闭本进程刚打开（或复用）的句柄，不持有所有权。
            unsafe {
                let _ = CloseHandle(handle);
            }
            Ok(None)
        } else {
            Ok(Some(Self { handle }))
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.handle);
            let _ = CloseHandle(self.handle);
        }
    }
}

/// 跨线程传递的事件句柄（HANDLE 内部为裸指针，由我们保证生命周期）。
struct SendHandle(HANDLE);

// SAFETY: 句柄在监听线程存活期间有效，且仅该线程访问。
unsafe impl Send for SendHandle {}

impl SendHandle {
    /// 阻塞等待事件并在触发时向通道发送激活信号。
    fn wait_loop(&self, tx: Sender<()>) {
        log::info!("激活信号监听线程已启动");
        loop {
            let result = unsafe { WaitForSingleObject(self.0, INFINITE) };
            if result.0 != 0 {
                log::warn!("激活信号等待失败，监听线程退出");
                break;
            }
            log::info!("激活事件触发，转发信号到 UI");
            if tx.send_blocking(()).is_err() {
                break;
            }
        }
    }
}
/// 创建命名事件并监听：事件触发时向通道发送激活信号（首实例调用）。
///
/// 返回守护线程句柄（进程存活期间保持监听）。
pub fn activation_listener(name: &str, tx: Sender<()>) -> Result<JoinHandle<()>> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let handle = unsafe {
        CreateEventW(None, false, false, windows::core::PCWSTR(wide.as_ptr()))
            .context("创建激活事件失败")?
    };
    let handle = SendHandle(handle);
    let thread = std::thread::Builder::new()
        .name("single-instance-activation".into())
        .spawn(move || handle.wait_loop(tx))?;
    Ok(thread)
}

/// 触发首实例的激活事件（第二实例调用）。
///
/// 返回 false 表示事件不存在（首实例未在运行）。
pub fn signal_activation(name: &str) -> bool {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { SetLastError(ERROR_SUCCESS) };
    let handle = unsafe {
        match CreateEventW(None, false, false, windows::core::PCWSTR(wide.as_ptr())) {
            Ok(h) => h,
            Err(_) => return false,
        }
    };
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if existed {
        unsafe {
            let _ = SetEvent(handle);
        }
    }
    log::info!("激活信号发送完成（事件已存在: {existed}）");
    unsafe {
        let _ = CloseHandle(handle);
    }
    existed
}
