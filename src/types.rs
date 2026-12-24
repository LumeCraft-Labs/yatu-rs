use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum CompressKind {
    CompressLevel,
    FileSize,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum OutputType {
    Original,
    #[serde(rename = "webp")]
    WebP,
    #[serde(rename = "png")]
    Png,
    #[serde(rename = "jpg")]
    Jpg,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum OutputDirKind {
    Original,
    Override,
    Custom,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum RatioType {
    Stretch,
    Crop,
}

/// 用户设置（持久化到本地）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub keep_ratio: bool,
    pub ratio_type: RatioType,
    pub compress_kind: CompressKind,
    pub expect_level: u8,
    pub expect_file_size_level: f64,
    pub expand_more_settings: bool,
    pub output_type: OutputType,
    pub output_dir_kind: OutputDirKind,
    pub output_dir: Option<String>,
    pub output_suffix: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            width: None,
            height: None,
            keep_ratio: true,
            ratio_type: RatioType::Stretch,
            compress_kind: CompressKind::CompressLevel,
            expect_level: 3,
            expect_file_size_level: 2.0,
            expand_more_settings: false,
            output_type: OutputType::Original,
            output_dir_kind: OutputDirKind::Original,
            output_dir: None,
            output_suffix: "-yatu".to_string(),
        }
    }
}

/// 压缩任务请求参数
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompressRequest {
    pub uuid: String,
    pub input: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub keep_ratio: bool,
    pub ratio_type: RatioType,
    pub level: Option<u8>,
    pub max_file_size: Option<f64>,
    pub output_dir: String,
    pub output_filename: String,
    pub output_file_type: OutputType,
    pub output_suffix: String,
}

/// 压缩结果
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompressResult {
    pub uuid: String,
    pub output_file_path: String,
    pub output_file_size: u64,
}

/// 检测到的图片格式
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ImageFormat {
    Jpeg,
    Png,
    Gif,
    Svg,
    WebP,
}

impl ImageFormat {
    pub fn extension(&self) -> &str {
        match self {
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Png => "png",
            ImageFormat::Gif => "gif",
            ImageFormat::Svg => "svg",
            ImageFormat::WebP => "webp",
        }
    }
}
