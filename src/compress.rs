use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::types::{CompressRequest, CompressResult, ImageFormat, OutputType};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// 获取 vendor 二进制路径
fn vendor_path(exe_name: &str) -> Result<PathBuf, String> {
    if let Ok(path) = std::env::current_exe()
        && let Some(directory) = path.parent()
    {
        let adjacent_path = directory.join("vendor").join(exe_name);
        if adjacent_path.is_file() {
            return Ok(adjacent_path);
        }
    }

    #[cfg(debug_assertions)]
    {
        let dev_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("vendor")
            .join(exe_name);
        if dev_path.is_file() {
            return Ok(dev_path);
        }
    }

    Err(format!("找不到外置 vendor 组件: {exe_name}"))
}

#[cfg(windows)]
pub fn verify_vendor() -> Result<(), String> {
    for (name, version_argument) in [
        ("cjpeg.exe", "-version"),
        ("cwebp.exe", "-version"),
        ("gifsicle.exe", "--version"),
        ("oxipng.exe", "--version"),
        ("pngquant.exe", "--version"),
    ] {
        let path = vendor_path(name)?;
        let mut command = Command::new(path);
        command
            .arg(version_argument)
            .creation_flags(CREATE_NO_WINDOW);
        let output = command
            .output()
            .map_err(|error| format!("运行 vendor 组件 {name} 失败: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "vendor 组件 {name} 校验失败: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    Ok(())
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
    let mut cmd = Command::new(vendor_path("cjpeg.exe")?);
    cmd.args([
        "-quality",
        &quality.to_string(),
        "-outfile",
        output_path.to_str().unwrap_or_default(),
        input_path.to_str().unwrap_or_default(),
    ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let status = cmd.output().map_err(|e| format!("cjpeg 执行失败: {e}"))?;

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
    std::fs::copy(input_path, output_path).map_err(|e| format!("复制文件失败: {e}"))?;

    if level <= 2 {
        // 无损: oxipng
        let opt_level = if level <= 1 { "1" } else { "5" };
        let mut cmd = Command::new(vendor_path("oxipng.exe")?);
        cmd.args([
            "-o",
            opt_level,
            "--strip",
            "safe",
            output_path.to_str().unwrap_or_default(),
        ]);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let status = cmd.output().map_err(|e| format!("oxipng 执行失败: {e}"))?;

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
        let mut cmd = Command::new(vendor_path("pngquant.exe")?);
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
        let status = cmd
            .output()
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

    let mut cmd = Command::new(vendor_path("gifsicle.exe")?);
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
    let status = cmd
        .output()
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

    let mut cmd = Command::new(vendor_path("cwebp.exe")?);
    cmd.args([
        "-q",
        &quality.to_string(),
        input_path.to_str().unwrap_or_default(),
        "-o",
        output_path.to_str().unwrap_or_default(),
    ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let status = cmd.output().map_err(|e| format!("cwebp 执行失败: {e}"))?;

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
    let content = std::fs::read_to_string(input_path).map_err(|e| format!("读取 SVG 失败: {e}"))?;

    // 基础 SVG 优化: 移除注释、多余空白
    let mut result = String::with_capacity(content.len());
    let mut in_comment = false;
    let chars: Vec<char> = content.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if !in_comment
            && i + 3 < chars.len()
            && chars[i..i + 4].iter().collect::<String>() == "<!--"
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
    output_path: &Path,
    target_kb: f64,
    source_format: ImageFormat,
    target_format: ImageFormat,
    max_level: u8,
) -> Result<(), String> {
    let target_bytes = (target_kb * 1000.0) as u64;
    let input_size = std::fs::metadata(input_path)
        .map_err(|e| format!("读取文件失败: {e}"))?
        .len();

    let ratio = (target_bytes as f64 / input_size as f64).min(1.0);
    let initial_level = ((1.0 - ratio) * max_level as f64).clamp(1.0, max_level as f64) as u8;

    let temp_dir = tempfile::tempdir().map_err(|e| format!("创建临时目录失败: {e}"))?;
    let ext = target_format.extension();
    let best_output = temp_dir.path().join(format!("best.{ext}"));

    // 第一次压缩
    let temp_out = temp_dir.path().join(format!("iter0.{ext}"));
    write_output(
        input_path,
        &temp_out,
        source_format,
        target_format,
        initial_level,
        temp_dir.path(),
    )?;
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

        let level = ((1.0 - current_ratio) * max_level as f64).clamp(1.0, max_level as f64) as u8;
        let iter_out = temp_dir.path().join(format!("iter{iteration}.{ext}"));
        write_output(
            input_path,
            &iter_out,
            source_format,
            target_format,
            level,
            temp_dir.path(),
        )?;

        let new_size = std::fs::metadata(&iter_out)
            .map_err(|e| format!("读取失败: {e}"))?
            .len();

        if new_size == last_size {
            break;
        }

        std::fs::copy(&iter_out, &best_output).map_err(|e| format!("复制失败: {e}"))?;
        last_size = new_size;
    }

    std::fs::copy(&best_output, output_path).map_err(|e| format!("写入输出文件失败: {e}"))?;
    Ok(())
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

fn convert_to_png(input_path: &Path, output_path: &Path) -> Result<(), String> {
    let image =
        image::open(input_path).map_err(|e| format!("读取栅格图片进行 PNG 转换失败: {e}"))?;
    image
        .save_with_format(output_path, image::ImageFormat::Png)
        .map_err(|e| format!("转换 PNG 失败: {e}"))
}

fn convert_to_jpeg(input_path: &Path, output_path: &Path, level: u8) -> Result<(), String> {
    let image =
        image::open(input_path).map_err(|e| format!("读取栅格图片进行 JPEG 转换失败: {e}"))?;
    let quality = (100u8).saturating_sub(level).max(1);
    let file =
        std::fs::File::create(output_path).map_err(|e| format!("创建 JPEG 输出文件失败: {e}"))?;
    let mut writer = std::io::BufWriter::new(file);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, quality)
        .encode_image(&image)
        .map_err(|e| format!("转换 JPEG 失败: {e}"))
}

fn convert_to_webp_with_image(input_path: &Path, output_path: &Path) -> Result<(), String> {
    let image =
        image::open(input_path).map_err(|e| format!("读取栅格图片进行 WebP 转换失败: {e}"))?;
    image
        .save_with_format(output_path, image::ImageFormat::WebP)
        .map_err(|e| format!("转换 WebP 失败: {e}"))
}

fn is_animated_gif(input_path: &Path) -> Result<bool, String> {
    use image::AnimationDecoder;

    let file = std::fs::File::open(input_path).map_err(|e| format!("读取 GIF 帧信息失败: {e}"))?;
    let decoder = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(file))
        .map_err(|e| format!("解析 GIF 失败: {e}"))?;
    let mut frames = decoder.into_frames();
    frames
        .next()
        .transpose()
        .map_err(|e| format!("读取 GIF 首帧失败: {e}"))?;
    let second = frames
        .next()
        .transpose()
        .map_err(|e| format!("读取 GIF 第二帧失败: {e}"))?;
    Ok(second.is_some())
}

fn write_output(
    input_path: &Path,
    output_path: &Path,
    source_format: ImageFormat,
    target_format: ImageFormat,
    level: u8,
    temp_dir: &Path,
) -> Result<(), String> {
    if source_format == target_format {
        return do_compress_by_format(input_path, output_path, target_format, level);
    }

    if source_format == ImageFormat::Svg {
        return Err(format!(
            "format_conversion_unsupported: SVG -> {}",
            target_format.extension()
        ));
    }

    if source_format == ImageFormat::Gif && is_animated_gif(input_path)? {
        return Err("animated_gif_conversion_unsupported".to_string());
    }

    match target_format {
        ImageFormat::Png => {
            let decoded_path = temp_dir.join("decoded.png");
            convert_to_png(input_path, &decoded_path)?;
            compress_png(&decoded_path, output_path, level)
        }
        ImageFormat::Jpeg
            if matches!(
                source_format,
                ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::Gif
            ) =>
        {
            compress_jpeg(input_path, output_path, level)
        }
        ImageFormat::Jpeg => convert_to_jpeg(input_path, output_path, level),
        ImageFormat::WebP if source_format == ImageFormat::Gif => {
            convert_to_webp_with_image(input_path, output_path)
        }
        ImageFormat::WebP => convert_to_webp(input_path, output_path, level),
        ImageFormat::Gif => Err("format_conversion_unsupported: target GIF".to_string()),
        ImageFormat::Svg => Err("format_conversion_unsupported: target SVG".to_string()),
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
    let output_path = Path::new(&request.output_dir).join(format!(
        "{}{}.{}",
        request.output_filename, request.output_suffix, output_ext
    ));

    // 确保输出目录存在
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建输出目录失败: {e}"))?;
    }

    let temp_dir = tempfile::tempdir().map_err(|e| format!("创建临时目录失败: {e}"))?;

    let target_format = match request.output_file_type {
        OutputType::Original => format,
        OutputType::WebP => ImageFormat::WebP,
        OutputType::Png => ImageFormat::Png,
        OutputType::Jpg => ImageFormat::Jpeg,
    };
    let format_changed = target_format != format;

    let level = request.level.unwrap_or(3);

    if let Some(max_file_size) = request.max_file_size {
        let max_level = match target_format {
            ImageFormat::Jpeg => 100,
            _ => 10,
        };
        compress_with_max_file_size(
            input_path,
            &output_path,
            max_file_size,
            format,
            target_format,
            max_level,
        )?;
    } else {
        write_output(
            input_path,
            &output_path,
            format,
            target_format,
            level,
            temp_dir.path(),
        )?;
    }

    // 检查输出文件
    let output_data = std::fs::read(&output_path).map_err(|_| "no_output_file".to_string())?;
    let output_size = output_data.len() as u64;
    let actual_format = detect_format(&output_data);
    if actual_format != Some(target_format) {
        let _ = std::fs::remove_file(&output_path);
        return Err("output_format_mismatch".to_string());
    }
    let persisted_size = std::fs::metadata(&output_path)
        .map_err(|_| "no_output_file".to_string())?
        .len();

    if output_size == 0 {
        let _ = std::fs::remove_file(&output_path);
        return Err("no_output_file".to_string());
    }

    if persisted_size != output_size {
        let _ = std::fs::remove_file(&output_path);
        return Err("output_file_changed".to_string());
    }

    if !format_changed && output_size >= original_size {
        let _ = std::fs::remove_file(&output_path);
        return Err("output_file_larger".to_string());
    }

    Ok(CompressResult {
        uuid: request.uuid.clone(),
        output_file_path: output_path.to_string_lossy().to_string(),
        output_file_size: output_size,
    })
}

#[cfg(test)]
mod tests {
    use super::{compress, compress_jpeg, detect_format};
    use crate::types::{CompressRequest, ImageFormat, OutputType, RatioType};
    use std::path::Path;

    const STATIC_GIF: &[u8] = &[
        0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0xff, 0xff,
        0xff, 0x00, 0x00, 0x00, 0x2c, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02,
        0x02, 0x44, 0x01, 0x00, 0x3b,
    ];

    #[test]
    #[cfg(windows)]
    fn raster_format_conversion_matches_output_signature() {
        let fixtures = tempfile::tempdir().unwrap();
        let png_path = fixtures.path().join("source.png");
        let jpeg_path = fixtures.path().join("source.jpg");
        let gif_path = fixtures.path().join("source.gif");
        std::fs::write(&png_path, include_bytes!("../assets/icon.png")).unwrap();
        compress_jpeg(&png_path, &jpeg_path, 3).unwrap();
        std::fs::write(&gif_path, STATIC_GIF).unwrap();

        let sources = [
            (&png_path, ImageFormat::Png),
            (&jpeg_path, ImageFormat::Jpeg),
            (&gif_path, ImageFormat::Gif),
        ];
        let targets = [
            (OutputType::Png, ImageFormat::Png),
            (OutputType::Jpg, ImageFormat::Jpeg),
            (OutputType::WebP, ImageFormat::WebP),
        ];

        for (input, source_format) in sources {
            for (output_type, target_format) in &targets {
                if source_format == *target_format {
                    continue;
                }

                let result = compress(&request(input, fixtures.path(), output_type)).unwrap();
                let output = std::fs::read(&result.output_file_path).unwrap();
                assert_eq!(
                    detect_format(&output),
                    Some(*target_format),
                    "{} -> {:?} wrote the wrong format",
                    input.display(),
                    output_type
                );
            }
        }
    }

    #[test]
    #[cfg(windows)]
    fn svg_raster_conversion_is_reported_as_unsupported() {
        let fixtures = tempfile::tempdir().unwrap();
        let svg_path = fixtures.path().join("source.svg");
        std::fs::write(
            &svg_path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" fill="#1363db"/></svg>"##,
        )
        .unwrap();

        for output_type in [OutputType::Png, OutputType::Jpg, OutputType::WebP] {
            let error = compress(&request(&svg_path, fixtures.path(), &output_type)).unwrap_err();
            assert!(
                error.contains("format_conversion_unsupported"),
                "unexpected SVG conversion result: {error}"
            );
        }
    }

    #[test]
    #[cfg(windows)]
    fn max_file_size_mode_preserves_target_format() {
        let fixtures = tempfile::tempdir().unwrap();
        let png_path = fixtures.path().join("source.png");
        std::fs::write(&png_path, include_bytes!("../assets/icon.png")).unwrap();
        let mut request = request(&png_path, fixtures.path(), &OutputType::WebP);
        request.max_file_size = Some(100.0);
        request.level = None;

        let result = compress(&request).unwrap();
        let output = std::fs::read(result.output_file_path).unwrap();
        assert_eq!(detect_format(&output), Some(ImageFormat::WebP));
    }

    #[test]
    #[cfg(windows)]
    fn animated_gif_conversion_is_reported_as_unsupported() {
        let fixtures = tempfile::tempdir().unwrap();
        let gif_path = fixtures.path().join("animated.gif");
        let file = std::fs::File::create(&gif_path).unwrap();
        let mut encoder = image::codecs::gif::GifEncoder::new(file);
        let first = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let second = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 255, 0, 255]));
        encoder.encode_frame(image::Frame::new(first)).unwrap();
        encoder.encode_frame(image::Frame::new(second)).unwrap();
        drop(encoder);

        for output_type in [OutputType::Png, OutputType::Jpg, OutputType::WebP] {
            let error = compress(&request(&gif_path, fixtures.path(), &output_type)).unwrap_err();
            assert!(error.contains("animated_gif_conversion_unsupported"));
        }
    }

    fn request(input: &Path, output_dir: &Path, output_type: &OutputType) -> CompressRequest {
        CompressRequest {
            uuid: uuid::Uuid::new_v4().to_string(),
            input: input.to_string_lossy().into_owned(),
            width: None,
            height: None,
            keep_ratio: true,
            ratio_type: RatioType::Stretch,
            level: Some(3),
            max_file_size: None,
            output_dir: output_dir.to_string_lossy().into_owned(),
            output_filename: format!(
                "{}-{:?}",
                input.file_stem().unwrap().to_string_lossy(),
                output_type
            ),
            output_file_type: *output_type,
            output_suffix: String::new(),
        }
    }
}
