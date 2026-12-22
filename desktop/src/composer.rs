// Mesa can emulate the complete shader pipeline on the CPU. In an explicitly
// software-only session, keep the animation on the 2D path from the first frame.
pub fn software_rendering() -> bool {
    cfg!(target_os = "linux")
        && std::env::var("LIBGL_ALWAYS_SOFTWARE")
            .is_ok_and(|s| matches!(s.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}
