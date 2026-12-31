//! Thread priority for the processing (setting "Processing speed").
//!
//! On macOS, the background quality-of-service class runs a thread on the
//! efficiency cores of Apple silicon, with low power use. Threads that this
//! thread starts later (for example the ONNX Runtime thread pool) get the same
//! class.

use crate::settings::ProcessingSpeed;

/// Sets the priority of the calling thread for the processing speed.
pub fn apply(speed: ProcessingSpeed) {
    #[cfg(target_os = "macos")]
    {
        let class = match speed {
            ProcessingSpeed::Normal => libc::qos_class_t::QOS_CLASS_DEFAULT,
            ProcessingSpeed::Gentle => libc::qos_class_t::QOS_CLASS_BACKGROUND,
        };
        // SAFETY: changes only the QoS class of the calling thread.
        let rc = unsafe { libc::pthread_set_qos_class_self_np(class, 0) };
        if rc != 0 {
            tracing::warn!(rc, "cannot set the thread priority");
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = speed;
}
