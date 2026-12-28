//! Whether this machine can run the GPU tests.

/// Tests skip themselves without a GPU. A machine that is there to test one
/// sets `AURASTITCH_REQUIRE_GPU=1`, and then they fail instead.
pub fn has_wgpu_adapter() -> bool {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        // wgpu/egl logs an error if XDG_RUNTIME_DIR is missing; /tmp is fine for tests.
        std::env::set_var("XDG_RUNTIME_DIR", "/tmp");
    }
    match pollster::block_on(aurastitch_gpu::wgpu_device::request_device(None)) {
        Ok(_) => true,
        Err(e) => {
            assert!(
                std::env::var_os("AURASTITCH_REQUIRE_GPU").is_none(),
                "AURASTITCH_REQUIRE_GPU is set: {e:#}"
            );
            false
        }
    }
}
