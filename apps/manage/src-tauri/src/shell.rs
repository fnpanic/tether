//! What Manage's code needs of Tauri: Tauri's own in the desktop app, small stand-ins on tokio in
//! the service build, which has no window.

#[cfg(feature = "desktop")]
pub use tauri::{async_runtime, AppHandle, Emitter, State};

#[cfg(feature = "service")]
pub use stand_ins::*;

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

        static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| Runtime::new().expect("the async runtime could not be started"));

        pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
            RUNTIME.block_on(f)
        }

        pub fn spawn_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
            RUNTIME.spawn_blocking(f)
        }
    }
}
