//! What Manage's code needs of Tauri: Tauri's own in the desktop app, small stand-ins on tokio in
//! the service build, which has no window.

#[cfg(feature = "desktop")]
pub use tauri::{async_runtime, AppHandle, Emitter, State};

#[cfg(feature = "service")]
pub use stand_ins::*;

/// What the relay's `teamaudit.rs` calls of tether-api, for the service's own log.
#[cfg(feature = "service")]
pub mod relay {
    use std::io;

    pub fn mkdirs(p: &std::path::Path, mode: u32) -> io::Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(mode).create(p)
    }

    pub mod audit {
        pub fn date(t: u64) -> String {
            crate::release::rfc3339(t)[..10].to_owned()
        }

        pub fn unescape(s: &str) -> String {
            url::form_urlencoded::parse(format!("v={s}").as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default()
        }
    }

    pub mod status {
        use std::{fs::File, io};

        /// On an error the file is cut back to its length before: no partly written line stays.
        pub fn append_whole(f: &File, bytes: &[u8], write: impl FnOnce(&File, &[u8]) -> io::Result<()>) -> io::Result<()> {
            let len = f.metadata()?.len();
            write(f, bytes).inspect_err(|_| {
                let _ = f.set_len(len);
            })
        }
    }
}

#[cfg(feature = "service")]
mod stand_ins {
    /// What a command works on, handed in by the caller.
    pub struct State<'a, T>(pub &'a T);

    impl<T> std::ops::Deref for State<'_, T> {
        type Target = T;
        fn deref(&self) -> &T {
            self.0
        }
    }

    /// Progress events go to the app's window only; the commands that send them are not offered here.
    #[derive(Clone)]
    pub struct AppHandle;

    pub trait Emitter {
        fn emit<P>(&self, _event: &str, _payload: P) -> Result<(), std::convert::Infallible> {
            Ok(())
        }
    }
    impl Emitter for AppHandle {}

    pub mod async_runtime {
        use std::sync::LazyLock;
        use tokio::{runtime::Runtime, task::JoinHandle};

        // One runtime per signed-in person: two threads each, not one per processor.
        static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("the async runtime could not be started"));

        pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
            RUNTIME.block_on(f)
        }

        pub fn spawn_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
            RUNTIME.spawn_blocking(f)
        }
    }
}
