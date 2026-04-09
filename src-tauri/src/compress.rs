use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::types::{CompressRequest, CompressResult, ImageFormat, OutputType};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// 获取 vendor 二进制路径
fn vendor_path(exe_name: &str) -> PathBuf {
    let mut path = std::env::current_exe().unwrap_or_default();
    path.pop(); // 去掉可执行文件名

    // 开发时: src-tauri/vendor/
    let dev_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("vendor").join(exe_name);
    if dev_path.exists() {
        return dev_path;
    }

    // 打包后: resources/vendor/
    let resource_path = path.join("vendor").join(exe_name);
    if resource_path.exists() {
        return resource_path;
    }

    // fallback
    PathBuf::from(exe_name)
}

/// 检测文件格式
pub fn detect_format(data: &[u8]) -> Option<ImageFormat> {
    if let Some(info) = infer::get(data) {
        match info.mime_type() {
            "image/jpeg" => return Some(ImageFormat::Jpeg),
            "image/png" => return Some(ImageFormat::Png),
            "image/gif" => return Some(ImageFormat::Gif),
            "image/webp" => return Some(ImageFormat::WebP),
            _ => {}
        }
    }
    // SVG 不基于魔数，检查文本内容
    let text = std::str::from_utf8(&data[..data.len().min(1024)]).unwrap_or("");
    if text.contains("<svg") || text.contains("<?xml") && text.contains("svg") {
        return Some(ImageFormat::Svg);
    }
    None
}

/// JPEG 压缩: quality = 100 - level
fn compress_jpeg(input_path: &Path, output_path: &Path, level: u8) -> Result<(), String> {
    let quality = (100u8).saturating_sub(level).max(1);
    let mut cmd = Command::new(vendor_path("cjpeg.exe"));
    cmd.args([
            "-quality",
            &quality.to_string(),
            "-outfile",
            output_path.to_str().unwrap_or_default(),
            input_path.to_str().unwrap_or_default(),
        ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let status = cmd.output()
        .map_err(|e| format!("cjpeg 执行失败: {e}"))?;

    if !status.status.success() {
        return Err(format!(
            "cjpeg 返回错误: {}",
            String::from_utf8_lossy(&status.stderr)
        ));
    }
    Ok(())
}

/// PNG 压缩 level<=2 用 oxipng 无损, level>=3 用 pngquant 有损
fn compress_png(input_path: &Path, output_path: &Path, level: u8) -> Result<(), String> {
    // 先复制文件到输出路径
    std::fs::copy(input_path, output_path)
        .map_err(|e| format!("复制文件失败: {e}"))?;

    if level <= 2 {
        // 无损: oxipng
        let opt_level = if level <= 1 { "1" } else { "5" };
        let mut cmd = Command::new(vendor_path("oxipng.exe"));
        cmd.args([
                "-o",
                opt_level,
                "--strip",
                "safe",
                output_path.to_str().unwrap_or_default(),
            ]);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let status = cmd.output()
            .map_err(|e| format!("oxipng 执行失败: {e}"))?;

        if !status.status.success() {
            return Err(format!(
                "oxipng 返回错误: {}",
                String::from_utf8_lossy(&status.stderr)
            ));
        }
    } else {
        // 有损: pngquant
        let clamped = (level as f64).clamp(3.0, 10.0);
        let speed = (10.0 - 8.0 * (clamped - 3.0) / 7.0).round() as u8;
        let base_quality = (65.0 - 45.0 * (clamped - 3.0) / 7.0).round() as u8;
        let q_min = base_quality + 5;
        let q_max = (base_quality + 35).min(100);

        let quality_arg = format!("{q_min}-{q_max}");
        let mut cmd = Command::new(vendor_path("pngquant.exe"));
        cmd.args([
                "--quality",
                &quality_arg,
                "--speed",
                &speed.to_string(),
                "--force",
                "--output",
                output_path.to_str().unwrap_or_default(),
                "--",
                input_path.to_str().unwrap_or_default(),
            ]);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let status = cmd.output()
            .map_err(|e| format!("pngquant 执行失败: {e}"))?;

        // pngquant returns 99 when quality can't be met, treat as non-error
        if !status.status.success() && status.status.code() != Some(99) {
            return Err(format!(
                "pngquant 返回错误: {}",
                String::from_utf8_lossy(&status.stderr)
            ));
        }
    }
    Ok(())
}

/// GIF 压缩
fn compress_gif(input_path: &Path, output_path: &Path, level: u8) -> Result<(), String> {
    let colors = ((10.0 - level as f64) / 9.0 * 223.0).round() as u32 + 32;
    let colors = colors.clamp(2, 256);

    let mut cmd = Command::new(vendor_path("gifsicle.exe"));
    cmd.args([
            "-O3",
            "--colors",
            &colors.to_string(),
            "-o",
            output_path.to_str().unwrap_or_default(),
            input_path.to_str().unwrap_or_default(),
        ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let status = cmd.output()
        .map_err(|e| format!("gifsicle 执行失败: {e}"))?;

    if !status.status.success() {
        return Err(format!(
            "gifsicle 返回错误: {}",
            String::from_utf8_lossy(&status.stderr)
        ));
    }
    Ok(())
}

/// WebP 转换
fn convert_to_webp(input_path: &Path, output_path: &Path, level: u8) -> Result<(), String> {
    let quality = (100.0 - 5.0 * level as f64).round() as u8;
    let quality = quality.max(1);

    let mut cmd = Command::new(vendor_path("cwebp.exe"));
    cmd.args([
            "-q",
            &quality.to_string(),
            input_path.to_str().unwrap_or_default(),
            "-o",
            output_path.to_str().unwrap_or_default(),
        ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let status = cmd.output()
        .map_err(|e| format!("cwebp 执行失败: {e}"))?;

    if !status.status.success() {
        return Err(format!(
            "cwebp 返回错误: {}",
            String::from_utf8_lossy(&status.stderr)
        ));
    }
    Ok(())
}

/// SVG 压缩 (基础: 移除注释和多余空白)
fn compress_svg(input_path: &Path, output_path: &Path) -> Result<(), String> {
    let content = std::fs::read_to_string(input_path)
        .map_err(|e| format!("读取 SVG 失败: {e}"))?;

    // 基础 SVG 优化: 移除注释、多余空白
    let mut result = String::with_capacity(content.len());
    let mut in_comment = false;
    let chars: Vec<char> = content.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if !in_comment && i + 3 < chars.len() && chars[i..i + 4].iter().collect::<String>() == "<!--"
        {
            in_comment = true;
            i += 4;
            continue;
        }
        if in_comment && i + 2 < chars.len() && chars[i..i + 3].iter().collect::<String>() == "-->"
        {
            in_comment = false;
            i += 3;
            continue;
        }
        if !in_comment {
            result.push(chars[i]);
        }
        i += 1;
    }

    // 移除多余空白
    let result = result
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    std::fs::write(output_path, &result).map_err(|e| format!("写入 SVG 失败: {e}"))?;
    Ok(())
}

/// 二分法逼近目标文件大小
fn compress_with_max_file_size(
    input_path: &Path,
    target_kb: f64,
    format: ImageFormat,
    max_level: u8,
) -> Result<PathBuf, String> {
    let target_bytes = (target_kb * 1000.0) as u64;
    let input_size = std::fs::metadata(input_path)
        .map_err(|e| format!("读取文件失败: {e}"))?
        .len();

    let ratio = (target_bytes as f64 / input_size as f64).min(1.0);
    let initial_level = ((1.0 - ratio) * max_level as f64).clamp(1.0, max_level as f64) as u8;

    let temp_dir = tempfile::tempdir().map_err(|e| format!("创建临时目录失败: {e}"))?;
    let ext = format.extension();
    let best_output = temp_dir.path().join(format!("best.{ext}"));

    // 第一次压缩
    let temp_out = temp_dir.path().join(format!("iter0.{ext}"));
    do_compress_by_format(input_path, &temp_out, format, initial_level)?;
    std::fs::copy(&temp_out, &best_output).map_err(|e| format!("复制失败: {e}"))?;

    let mut last_size = std::fs::metadata(&temp_out)
        .map_err(|e| format!("读取失败: {e}"))?
        .len();
    let mut low = 0.0_f64;
    let mut high = 1.0_f64;
    let mut current_ratio = ratio;

    for iteration in 1..=5 {
        if last_size <= target_bytes && last_size > target_bytes.saturating_sub(10000) {
            break;
        }

        if last_size < target_bytes {
            low = current_ratio;
        } else {
            high = current_ratio;
        }
        current_ratio = (high + low) / 2.0;

        let level =
            ((1.0 - current_ratio) * max_level as f64).clamp(1.0, max_level as f64) as u8;
        let iter_out = temp_dir.path().join(format!("iter{iteration}.{ext}"));
        do_compress_by_format(input_path, &iter_out, format, level)?;

        let new_size = std::fs::metadata(&iter_out)
            .map_err(|e| format!("读取失败: {e}"))?
            .len();

        if new_size == last_size {
            break;
        }

        std::fs::copy(&iter_out, &best_output).map_err(|e| format!("复制失败: {e}"))?;
        last_size = new_size;
    }

    Ok(best_output)
}

/// 按格式选择压缩方法
fn do_compress_by_format(
    input_path: &Path,
    output_path: &Path,
    format: ImageFormat,
    level: u8,
) -> Result<(), String> {
    match format {
        ImageFormat::Jpeg => compress_jpeg(input_path, output_path, level),
        ImageFormat::Png => compress_png(input_path, output_path, level),
        ImageFormat::Gif => compress_gif(input_path, output_path, level),
        ImageFormat::Svg => compress_svg(input_path, output_path),
        ImageFormat::WebP => convert_to_webp(input_path, output_path, level),
    }
}

/// 主压缩入口
pub fn compress(request: &CompressRequest) -> Result<CompressResult, String> {
    let input_path = Path::new(&request.input);

    // 验证输入文件存在
    if !input_path.exists() {
        return Err("open_file_failed".to_string());
    }

    let data = std::fs::read(input_path).map_err(|e| format!("open_file_failed: {e}"))?;
    let original_size = data.len() as u64;

    // 检测格式
    let format = detect_format(&data).ok_or("file type not supported")?;

    // 确定输出扩展名
    let output_ext = match &request.output_file_type {
        OutputType::Original => {
            // 保留原始扩展名
            input_path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or(format.extension())
                .to_string()
        }
        OutputType::WebP => "webp".to_string(),
        OutputType::Png => "png".to_string(),
        OutputType::Jpg => "jpg".to_string(),
    };

    // 构造输出路径
    let output_path = Path::new(&request.output_dir)
        .join(format!(
            "{}{}.{}",
            request.output_filename, request.output_suffix, output_ext
        ));

    // 确保输出目录存在
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建输出目录失败: {e}"))?;
    }

    let temp_dir = tempfile::tempdir().map_err(|e| format!("创建临时目录失败: {e}"))?;

    // 处理格式转换的情况
    let needs_convert = request.output_file_type != OutputType::Original
        && format != ImageFormat::Gif
        && format != ImageFormat::Svg;

    let target_format = if needs_convert {
        match &request.output_file_type {
            OutputType::WebP => ImageFormat::WebP,
            OutputType::Png => ImageFormat::Png,
            OutputType::Jpg => ImageFormat::Jpeg,
            OutputType::Original => format,
        }
    } else {
        format
    };

    let level = request.level.unwrap_or(3);

    if let Some(max_file_size) = request.max_file_size {
        // 目标文件大小模式
        let max_level = match format {
            ImageFormat::Jpeg => 100,
            _ => 10,
        };
        let best_result = compress_with_max_file_size(input_path, max_file_size, format, max_level)?;
        std::fs::copy(&best_result, &output_path)
            .map_err(|e| format!("写入输出文件失败: {e}"))?;
    } else if needs_convert && target_format == ImageFormat::WebP {
        // 转 WebP
        convert_to_webp(input_path, &output_path, level)?;
    } else if needs_convert {
        // 其他格式转换: 先压缩原格式，然后... (简单起见直接压缩目标格式)
        let temp_path = temp_dir
            .path()
            .join(format!("temp.{}", target_format.extension()));
        do_compress_by_format(input_path, &temp_path, format, level)?;
        // 如果源和目标格式不同，需要通过临时处理
        if format != target_format {
            std::fs::copy(&temp_path, &output_path)
                .map_err(|e| format!("写入输出文件失败: {e}"))?;
        } else {
            std::fs::copy(&temp_path, &output_path)
                .map_err(|e| format!("写入输出文件失败: {e}"))?;
        }
    } else {
        // 正常压缩
        do_compress_by_format(input_path, &output_path, format, level)?;
    }

    // 检查输出文件
    let output_size = std::fs::metadata(&output_path)
        .map_err(|_| "no_output_file".to_string())?
        .len();

    if output_size == 0 {
        let _ = std::fs::remove_file(&output_path);
        return Err("no_output_file".to_string());
    }

    if output_size >= original_size {
        let _ = std::fs::remove_file(&output_path);
        return Err("output_file_larger".to_string());
    }

    Ok(CompressResult {
        uuid: request.uuid.clone(),
        output_file_path: output_path.to_string_lossy().to_string(),
        output_file_size: output_size,
    })
}
