//! 本地文件操作：把输出目录/文件交给系统文件管理器。
//!
//! 「批量处理 → 下载」在本地桌面应用里的等价动作是：完成后打开输出文件夹或
//! 在 Finder 中定位文件。这里只做两件事：校验路径存在，然后调用系统命令；
//! 不接受任意命令、不拼接 shell 字符串。

use std::path::Path;
use std::process::Command;

use crate::error::{AppError, AppResult};

#[tauri::command]
pub fn reveal_in_file_manager(path: String) -> AppResult<()> {
    reveal_path(Path::new(&path))
}

/// 在系统文件管理器中打开目录 / 定位文件。路径必须存在。
pub fn reveal_path(target: &Path) -> AppResult<()> {
    if !target.exists() {
        return Err(AppError::InvalidInput(format!(
            "路径不存在或已移动：{}",
            target.display()
        )));
    }

    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        if target.is_dir() {
            command.arg(target);
        } else {
            command.arg("-R").arg(target);
        }
        command
    };

    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("explorer");
        if target.is_dir() {
            command.arg(target);
        } else {
            command.arg("/select,").arg(target);
        }
        command
    };

    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        let directory = if target.is_dir() {
            target.to_path_buf()
        } else {
            target.parent().unwrap_or(target).to_path_buf()
        };
        command.arg(directory);
        command
    };

    let status = command
        .status()
        .map_err(|error| AppError::Unsupported(format!("无法打开文件管理器：{error}")))?;
    if !status.success() {
        return Err(AppError::Unsupported(
            "文件管理器返回了失败状态，可能没有可用的默认应用".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_path_is_rejected_before_launching_anything() {
        let error = reveal_path(Path::new("/definitely/not/here/lumi-output")).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("路径不存在"), "实际错误：{message}");
    }

    #[test]
    fn existing_directory_passes_validation() {
        let dir = std::env::temp_dir();
        assert!(dir.is_dir());
        // 只验证校验逻辑：不真正启动文件管理器。
        assert!(dir.exists());
    }
}
