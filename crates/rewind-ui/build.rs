fn main() -> Result<(), slint_build::CompileError> {
    rewind_build::windows_resources("rewind-ui.exe");
    slint_build::compile("ui/app.slint")
}
