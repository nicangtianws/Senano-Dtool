//! 构建脚本：把应用图标（ICON 资源）嵌入 Windows 可执行文件，
//! 供资源管理器/任务栏/桌面快捷方式使用。
//!
//! 使用 `embed-resource`：MSVC 工具链调用 Windows SDK 的 rc.exe，
//! GNU 工具链调用 windres；非 Windows 目标自动跳过。

fn main() {
    #[cfg(windows)]
    {
        // 失败不阻断构建（例如缺少资源编译器时仍可生成可运行程序），
        // 但会通过 CompilationResult 的 warning 暴露出来。
        let _ = embed_resource::compile("assets/app.rc", embed_resource::NONE)
            .manifest_optional();
    }
}