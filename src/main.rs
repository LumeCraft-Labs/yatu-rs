#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod compress;
mod types;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};

use cpui::{
    Align, App, AppControl, Appearance, Bitmap, Color, FileDialog, FileDialogOutcome, IconName,
    Options, Style, TableColumn, TextScale, Theme, Ui, Waker,
};
use uuid::Uuid;

use types::{
    CompressKind, CompressRequest, CompressResult, OutputDirKind, OutputType, RatioType, Settings,
};

const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "gif", "svg"];
const FILE_SIZE_MAP: [f64; 8] = [
    0.0, 10.0, 100.0, 500.0, 1_000.0, 2_000.0, 5_000.0, 100_000.0,
];
const COLOR_PRIMARY: Color = Color::hex(0x1363db);
const COLOR_SUCCESS: Color = Color::hex(0x31b91b);
const COLOR_ERROR: Color = Color::hex(0xf45555);
const COLOR_WAITING: Color = Color::hex(0x4f95ff);
const COLOR_TEXT: Color = Color::hex(0x333333);
const COLOR_TEXT_SECONDARY: Color = Color::hex(0x666666);
const COLOR_TEXT_DISABLED: Color = Color::hex(0x999999);
const COLOR_GRAY_ICON: Color = Color::hex(0x969696);
const COLOR_BORDER: Color = Color::hex(0xececec);
const COLOR_BACKGROUND: Color = Color::hex(0xf8f9fb);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskStatus {
    Created,
    Processing,
    Done,
    LargerOutput,
    Error,
}

#[derive(Debug)]
struct ImageTask {
    uuid: String,
    original_file_path: PathBuf,
    original_file_size: u64,
    compressed_file_path: Option<PathBuf>,
    compressed_file_size: Option<u64>,
    status: TaskStatus,
    error: Option<String>,
}

struct Completion {
    uuid: String,
    result: Result<CompressResult, String>,
}

struct YatuApp {
    tasks: Vec<ImageTask>,
    settings: Settings,
    width_input: String,
    height_input: String,
    completion_tx: Sender<Completion>,
    completion_rx: Receiver<Completion>,
    in_flight: usize,
    max_concurrency: usize,
    notice: Option<String>,
}

impl YatuApp {
    fn new() -> Self {
        let (settings, notice) = match load_settings() {
            Ok(settings) => (settings, None),
            Err(error) => (
                Settings::default(),
                Some(format!("读取设置失败，已使用默认值: {error}")),
            ),
        };
        let width_input = settings
            .width
            .map(|width| width.to_string())
            .unwrap_or_default();
        let height_input = settings
            .height
            .map(|height| height.to_string())
            .unwrap_or_default();
        let (completion_tx, completion_rx) = mpsc::channel();
        let available = std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(2);

        Self {
            tasks: Vec::new(),
            settings,
            width_input,
            height_input,
            completion_tx,
            completion_rx,
            in_flight: 0,
            max_concurrency: available.saturating_sub(1).max(1),
            notice,
        }
    }

    fn add_paths(&mut self, paths: Vec<PathBuf>) {
        let mut skipped = 0;

        for path in paths {
            let extension = path
                .extension()
                .and_then(|extension| extension.to_str())
                .map(str::to_ascii_lowercase);
            if !extension
                .as_deref()
                .is_some_and(|extension| IMAGE_EXTENSIONS.contains(&extension))
            {
                skipped += 1;
                continue;
            }
            if self
                .tasks
                .iter()
                .any(|task| task.original_file_path == path)
            {
                continue;
            }

            let (original_file_size, status, error) = match std::fs::metadata(&path) {
                Ok(metadata) if metadata.is_file() => (metadata.len(), TaskStatus::Created, None),
                Ok(_) => (0, TaskStatus::Error, Some("所选路径不是文件".to_string())),
                Err(error) => (
                    0,
                    TaskStatus::Error,
                    Some(format!("读取文件信息失败: {error}")),
                ),
            };

            self.tasks.push(ImageTask {
                uuid: Uuid::new_v4().to_string(),
                original_file_path: path,
                original_file_size,
                compressed_file_path: None,
                compressed_file_size: None,
                status,
                error,
            });
        }

        if skipped > 0 {
            self.notice = Some(format!("已忽略 {skipped} 个不支持的文件"));
        }
    }

    fn request_for(&self, task: &ImageTask) -> Result<CompressRequest, String> {
        let input = task.original_file_path.to_string_lossy().into_owned();
        let original_dir = task
            .original_file_path
            .parent()
            .ok_or_else(|| "无法获取原文件目录".to_string())?;
        let output_dir = match self.settings.output_dir_kind {
            OutputDirKind::Custom if self.settings.output_dir.is_some() => {
                self.settings.output_dir.clone().unwrap()
            }
            _ => original_dir.to_string_lossy().into_owned(),
        };
        let output_filename = task
            .original_file_path
            .file_stem()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .ok_or_else(|| "无法获取文件名".to_string())?;
        let output_suffix = if self.settings.output_dir_kind == OutputDirKind::Override {
            String::new()
        } else {
            self.settings.output_suffix.clone()
        };

        Ok(CompressRequest {
            uuid: task.uuid.clone(),
            input,
            width: self.settings.width,
            height: self.settings.height,
            keep_ratio: self.settings.keep_ratio,
            ratio_type: self.settings.ratio_type,
            level: (self.settings.compress_kind == CompressKind::CompressLevel)
                .then_some(self.settings.expect_level),
            max_file_size: (self.settings.compress_kind == CompressKind::FileSize)
                .then_some(file_size_level_to_kb(self.settings.expect_file_size_level)),
            output_dir,
            output_filename,
            output_file_type: self.settings.output_type,
            output_suffix,
        })
    }

    fn schedule_pending(&mut self, waker: Waker) {
        while self.in_flight < self.max_concurrency {
            let Some(index) = self
                .tasks
                .iter()
                .position(|task| task.status == TaskStatus::Created)
            else {
                break;
            };

            let request = match self.request_for(&self.tasks[index]) {
                Ok(request) => request,
                Err(error) => {
                    self.tasks[index].status = TaskStatus::Error;
                    self.tasks[index].error = Some(error.clone());
                    self.notice = Some(error);
                    continue;
                }
            };

            let sender = self.completion_tx.clone();
            let task_waker = waker.clone();
            let uuid = request.uuid.clone();
            self.tasks[index].status = TaskStatus::Processing;
            self.tasks[index].error = None;

            match std::thread::Builder::new()
                .name("yatu-compress".to_string())
                .spawn(move || {
                    let result = compress::compress(&request);
                    if let Err(error) = sender.send(Completion {
                        uuid: request.uuid,
                        result,
                    }) {
                        eprintln!("提交压缩结果失败: {error}");
                    }
                    task_waker.wake();
                }) {
                Ok(_) => self.in_flight += 1,
                Err(error) => {
                    let message = format!("启动压缩线程失败: {error}");
                    self.tasks[index].status = TaskStatus::Error;
                    self.tasks[index].error = Some(message.clone());
                    self.notice = Some(message);
                    eprintln!("无法启动任务 {uuid}");
                }
            }
        }
    }

    fn process_completions(&mut self) {
        while let Ok(completion) = self.completion_rx.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            let Some(task) = self
                .tasks
                .iter_mut()
                .find(|task| task.uuid == completion.uuid)
            else {
                continue;
            };

            match completion.result {
                Ok(result) => {
                    task.status = TaskStatus::Done;
                    task.compressed_file_path = Some(PathBuf::from(result.output_file_path));
                    task.compressed_file_size = Some(result.output_file_size);
                    task.error = None;
                }
                Err(error)
                    if error == "output_file_larger" || error.contains("output_file_larger") =>
                {
                    task.status = TaskStatus::LargerOutput;
                    task.error = Some("当前设置无法生成更小的图片".to_string());
                }
                Err(error) => {
                    task.status = TaskStatus::Error;
                    task.error = Some(error);
                }
            }
        }
    }

    fn redo_all(&mut self) {
        for task in &mut self.tasks {
            task.status = TaskStatus::Created;
            task.compressed_file_path = None;
            task.compressed_file_size = None;
            task.error = None;
        }
    }

    fn persist_settings(&mut self) {
        if let Err(error) = save_settings(&self.settings) {
            self.notice = Some(format!("保存设置失败: {error}"));
        }
    }

    fn open_in_explorer(&mut self, path: &Path) {
        let directory = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };

        let result = open_path(directory);
        if let Err(error) = result {
            self.notice = Some(format!("打开文件夹失败: {error}"));
        }
    }

    fn handle_host_events(&mut self, ui: &Ui<'_>) {
        let mut image_paths = None;
        match ui.file_dialog_outcome("add-images") {
            Some(FileDialogOutcome::Chosen(paths)) => image_paths = Some(paths.to_vec()),
            Some(FileDialogOutcome::Unavailable) => {
                self.notice = Some("系统无法打开文件选择窗口".to_string());
            }
            Some(FileDialogOutcome::Cancelled) | None => {}
            _ => {}
        }

        let mut output_folder = None;
        match ui.file_dialog_outcome("output-folder") {
            Some(FileDialogOutcome::Chosen(paths)) => {
                output_folder = paths.first().map(|path| path.to_path_buf());
            }
            Some(FileDialogOutcome::Unavailable) => {
                self.notice = Some("系统无法打开文件夹选择窗口".to_string());
            }
            Some(FileDialogOutcome::Cancelled) | None => {}
            _ => {}
        }

        let dropped = ui.dropped_files().to_vec();
        if let Some(paths) = image_paths {
            self.add_paths(paths);
        }
        if !dropped.is_empty() {
            self.add_paths(dropped);
        }
        if let Some(folder) = output_folder {
            self.settings.output_dir = Some(folder.to_string_lossy().into_owned());
            self.persist_settings();
        }
    }

    fn main_panel(&mut self, ui: &mut Ui<'_>) {
        let hovering = ui.files_hovering();
        let background = if hovering {
            Color::hex(0xffffff).alpha(0.75)
        } else {
            COLOR_BACKGROUND
        };

        ui.container(Style::column().w_fill().h_fill().min_h(300).bg(background))
            .children(|ui| {
                if self.tasks.is_empty() {
                    ui.column().fill().center().children(|ui| {
                        ui.icon(IconName::Image)
                            .size(72)
                            .text_color(COLOR_TEXT_SECONDARY);
                        ui.container(Style::default().h(8)).children(|_| {});
                        ui.text(if hovering {
                            "松开鼠标添加图片"
                        } else {
                            "拖入图片开始压缩"
                        })
                        .text_size(16)
                        .text_color(COLOR_TEXT);
                        ui.container(Style::default().h(8)).children(|_| {});
                        ui.text("支持 JPG / PNG / GIF / SVG 格式")
                            .text_size(14)
                            .text_color(COLOR_TEXT_SECONDARY);
                    });
                    return;
                }

                if hovering {
                    ui.row()
                        .w_fill()
                        .h(32)
                        .justify_center()
                        .items_center()
                        .children(|ui| {
                            ui.icon(IconName::Download).text_color(COLOR_PRIMARY);
                            ui.text("松开鼠标添加图片")
                                .text_color(COLOR_TEXT)
                                .text_size(13);
                        });
                }
                self.task_table(ui);
            });
    }

    fn task_table(&mut self, ui: &mut Ui<'_>) {
        let columns = [
            TableColumn::new("状态").w(60),
            TableColumn::new("文件名").w_fill(),
            TableColumn::new("原图大小").w(100).align(Align::End),
            TableColumn::new("压缩后大小").w(150).align(Align::End),
        ];
        let tasks = &self.tasks;
        let mut open_paths = Vec::new();

        ui.table(&columns, tasks.len()).h_fill().show(|row, index| {
            let task = &tasks[index];
            let response = row.response();
            row.cell(|ui| {
                ui.icon(task_status_icon(task.status))
                    .size(16)
                    .text_color(task_status_color(task.status));
            });
            row.cell(|ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(task.original_file_path.display())
                        .text_color(COLOR_TEXT)
                        .truncate()
                        .w_fill();
                    if response.hovered()
                        && ui
                            .button("打开文件夹")
                            .icon(IconName::FolderOpen)
                            .ghost()
                            .small()
                            .icon_only()
                            .tooltip("打开文件夹")
                            .clicked()
                    {
                        open_paths.push(
                            task.compressed_file_path
                                .as_deref()
                                .unwrap_or(task.original_file_path.as_path())
                                .to_path_buf(),
                        );
                    }
                });
            });
            row.text(format_size(task.original_file_size))
                .text_color(COLOR_TEXT);
            row.text(compressed_size_text(task))
                .text_color(task_result_color(task.status));
            row.tooltip(
                task.error
                    .as_deref()
                    .unwrap_or(task.original_file_path.to_str().unwrap_or("路径无法显示")),
            );
        });

        for path in open_paths {
            self.open_in_explorer(&path);
        }
    }

    fn notice_panel(&mut self, ui: &mut Ui<'_>) {
        let Some(notice) = self.notice.clone() else {
            return;
        };
        ui.container(
            Style::row()
                .w_fill()
                .h(30)
                .px(16)
                .gap(8)
                .items_center()
                .bg(Color::hex(0xffffff)),
        )
        .text_color(COLOR_ERROR)
        .children(|ui| {
            ui.icon(IconName::Warning).size(14);
            ui.text(notice).text_size(13).w_fill();
            if ui.button("关闭").ghost().small().clicked() {
                self.notice = None;
            }
        });
    }

    fn toolbar(&mut self, ui: &mut Ui<'_>) {
        let waker = ui.waker();
        let has_tasks = !self.tasks.is_empty();
        let idle = self.in_flight == 0;

        ui.container(
            Style::row()
                .w_fill()
                .h(40)
                .px(16)
                .items_center()
                .justify_between(),
        )
        .children(|ui| {
            ui.row().items_center().children(|ui| {
                if ui.button("添加图片").icon(IconName::Plus).link().clicked() {
                    ui.show_file_dialog(
                        "add-images",
                        FileDialog::open_files()
                            .title("添加图片")
                            .filter("图片", IMAGE_EXTENSIONS),
                    );
                }
            });
            ui.row().gap(12).items_center().children(|ui| {
                if ui
                    .button("清空列表")
                    .icon(IconName::Trash)
                    .ghost()
                    .disabled(!has_tasks)
                    .clicked()
                {
                    self.tasks.clear();
                }
                if ui
                    .button("再次压缩")
                    .icon(IconName::Refresh)
                    .ghost()
                    .disabled(!has_tasks || !idle)
                    .clicked()
                {
                    self.redo_all();
                    self.schedule_pending(waker.clone());
                }
            });
        });
    }

    fn basic_settings(&mut self, ui: &mut Ui<'_>) {
        let placeholder = if self.settings.keep_ratio {
            "自动"
        } else {
            "默认"
        };

        ui.container(Style::row().w_fill().min_h(104).px(16).py(8))
            .children(|ui| {
                ui.container(Style::column().w(272).pr(16).py(4).gap(8))
                    .children(|ui| {
                        ui.row().h(16).items_center().children(|ui| {
                            ui.icon(IconName::Expand)
                                .size(16)
                                .text_color(COLOR_TEXT_SECONDARY);
                        });

                        ui.row().h(28).gap(6).items_center().children(|ui| {
                            ui.text("宽度")
                                .text_size(13)
                                .text_color(COLOR_TEXT_SECONDARY)
                                .w(28);
                            let response = ui
                                .text_input(&mut self.width_input)
                                .placeholder(placeholder)
                                .max_length(6)
                                .w(84)
                                .response();
                            if response.changed() {
                                match parse_dimension(&self.width_input) {
                                    Ok(width) => {
                                        self.settings.width = width;
                                        if self.settings.keep_ratio && width.is_some() {
                                            self.settings.height = None;
                                            self.height_input.clear();
                                        }
                                        self.persist_settings();
                                    }
                                    Err(error) => self.notice = Some(error),
                                }
                            }
                            if response.lost_focus() && parse_dimension(&self.width_input).is_err()
                            {
                                self.width_input = dimension_text(self.settings.width);
                            }

                            ui.text("高度")
                                .text_size(13)
                                .text_color(COLOR_TEXT_SECONDARY)
                                .w(28);
                            let response = ui
                                .text_input(&mut self.height_input)
                                .placeholder(placeholder)
                                .max_length(6)
                                .w(84)
                                .response();
                            if response.changed() {
                                match parse_dimension(&self.height_input) {
                                    Ok(height) => {
                                        self.settings.height = height;
                                        if self.settings.keep_ratio && height.is_some() {
                                            self.settings.width = None;
                                            self.width_input.clear();
                                        }
                                        self.persist_settings();
                                    }
                                    Err(error) => self.notice = Some(error),
                                }
                            }
                            if response.lost_focus() && parse_dimension(&self.height_input).is_err()
                            {
                                self.height_input = dimension_text(self.settings.height);
                            }
                        });

                        if ui
                            .checkbox(&mut self.settings.keep_ratio, "保持原始宽高比")
                            .changed()
                        {
                            self.persist_settings();
                        }
                        if !self.settings.keep_ratio {
                            ui.row().gap(12).children(|ui| {
                                if ui
                                    .radio(
                                        &mut self.settings.ratio_type,
                                        RatioType::Stretch,
                                        "拉伸",
                                    )
                                    .changed()
                                {
                                    self.persist_settings();
                                }
                                if ui
                                    .radio(&mut self.settings.ratio_type, RatioType::Crop, "裁剪")
                                    .changed()
                                {
                                    self.persist_settings();
                                }
                            });
                        }
                    });

                ui.container(Style::default().w(1).h_fill().bg(COLOR_BORDER))
                    .children(|_| {});

                ui.container(Style::column().w_fill().pl(16).py(4).gap(8))
                    .children(|ui| {
                        ui.row().h(18).gap(8).items_center().children(|ui| {
                            ui.icon(IconName::Clock)
                                .size(16)
                                .text_color(COLOR_TEXT_SECONDARY);
                            ui.row().gap(12).items_center().children(|ui| {
                                if ui
                                    .radio(
                                        &mut self.settings.compress_kind,
                                        CompressKind::CompressLevel,
                                        "压缩强度",
                                    )
                                    .changed()
                                {
                                    self.persist_settings();
                                }
                                if ui
                                    .radio(
                                        &mut self.settings.compress_kind,
                                        CompressKind::FileSize,
                                        "文件大小",
                                    )
                                    .changed()
                                {
                                    self.persist_settings();
                                }
                            });
                        });

                        match self.settings.compress_kind {
                            CompressKind::CompressLevel => {
                                if ui
                                    .slider(&mut self.settings.expect_level, 1..=10)
                                    .step(1)
                                    .min_h(24)
                                    .w_fill()
                                    .changed()
                                {
                                    self.persist_settings();
                                }
                                ui.row().w_fill().justify_between().children(|ui| {
                                    for label in ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"]
                                    {
                                        ui.text(label)
                                            .text_size(11)
                                            .text_color(COLOR_TEXT_DISABLED);
                                    }
                                });
                            }
                            CompressKind::FileSize => {
                                if ui
                                    .slider(&mut self.settings.expect_file_size_level, 1.0..=7.0)
                                    .step(0.001)
                                    .min_h(24)
                                    .w_fill()
                                    .changed()
                                {
                                    self.persist_settings();
                                }
                                ui.row().w_fill().justify_between().children(|ui| {
                                    for label in
                                        ["10K", "100KB", "500KB", "1MB", "2MB", "5MB", "10M"]
                                    {
                                        ui.text(label)
                                            .text_size(11)
                                            .text_color(COLOR_TEXT_DISABLED);
                                    }
                                });
                            }
                        }
                    });
            });
    }

    fn more_settings(&mut self, ui: &mut Ui<'_>) {
        horizontal_rule(ui);

        let expanded = self.settings.expand_more_settings;
        let label = if expanded {
            "收起更多设置"
        } else {
            "显示更多设置"
        };
        let icon = if expanded {
            IconName::ChevronUp
        } else {
            IconName::ChevronDown
        };
        if ui.button(label).icon(icon).ghost().w_fill().clicked() {
            self.settings.expand_more_settings = !expanded;
            self.persist_settings();
        }

        if !self.settings.expand_more_settings {
            return;
        }

        ui.column().w_fill().px(16).children(|ui| {
            ui.row()
                .w_fill()
                .min_h(34)
                .py(6)
                .gap(12)
                .items_center()
                .children(|ui| {
                    ui.text("目标格式")
                        .text_size(13)
                        .text_color(COLOR_TEXT_SECONDARY)
                        .w(80);
                    ui.row().gap(12).items_center().children(|ui| {
                        if ui
                            .radio(
                                &mut self.settings.output_type,
                                OutputType::Original,
                                "原格式",
                            )
                            .changed()
                        {
                            self.persist_settings();
                        }
                        if ui
                            .radio(&mut self.settings.output_type, OutputType::WebP, "WebP")
                            .changed()
                        {
                            self.persist_settings();
                        }
                        if ui
                            .radio(&mut self.settings.output_type, OutputType::Png, "PNG")
                            .changed()
                        {
                            self.persist_settings();
                        }
                        if ui
                            .radio(&mut self.settings.output_type, OutputType::Jpg, "JPG")
                            .changed()
                        {
                            self.persist_settings();
                        }
                    });
                });

            ui.row().w_fill().min_h(34).py(6).gap(12).children(|ui| {
                ui.text("保存路径")
                    .text_size(13)
                    .text_color(COLOR_TEXT_SECONDARY)
                    .w(80)
                    .line_height(24);
                ui.column().gap(6).children(|ui| {
                    ui.row().gap(12).items_center().children(|ui| {
                        if ui
                            .radio(
                                &mut self.settings.output_dir_kind,
                                OutputDirKind::Original,
                                "原文件夹",
                            )
                            .changed()
                        {
                            self.persist_settings();
                        }
                        if ui
                            .radio(
                                &mut self.settings.output_dir_kind,
                                OutputDirKind::Override,
                                "覆盖原文件",
                            )
                            .changed()
                        {
                            self.persist_settings();
                        }
                        if ui
                            .radio(
                                &mut self.settings.output_dir_kind,
                                OutputDirKind::Custom,
                                "自定义文件夹",
                            )
                            .changed()
                        {
                            self.persist_settings();
                        }
                    });

                    if self.settings.output_dir_kind == OutputDirKind::Custom {
                        let mut output_dir = self.settings.output_dir.clone().unwrap_or_default();
                        let response = ui
                            .text_input(&mut output_dir)
                            .placeholder("点击设置文件夹")
                            .read_only()
                            .w(300)
                            .response();
                        if response.clicked() {
                            let mut dialog = FileDialog::open_folder().title("选择保存文件夹");
                            if let Some(directory) = self.settings.output_dir.as_deref() {
                                dialog = dialog.directory(directory);
                            }
                            ui.show_file_dialog("output-folder", dialog);
                        }
                    }
                });
            });

            if self.settings.output_dir_kind != OutputDirKind::Override {
                ui.row()
                    .w_fill()
                    .min_h(46)
                    .py(6)
                    .gap(12)
                    .items_center()
                    .children(|ui| {
                        ui.text("文件后缀")
                            .text_size(13)
                            .text_color(COLOR_TEXT_SECONDARY)
                            .w(80);
                        ui.row().gap(8).items_center().children(|ui| {
                            if ui
                                .text_input(&mut self.settings.output_suffix)
                                .max_length(20)
                                .w(120)
                                .changed()
                            {
                                self.persist_settings();
                            }
                            ui.row().children(|ui| {
                                ui.text("original_filename")
                                    .text_size(12)
                                    .text_color(COLOR_TEXT_DISABLED);
                                ui.text(&self.settings.output_suffix)
                                    .text_size(12)
                                    .text_color(COLOR_ERROR);
                                ui.text(format_args!(
                                    ".{}",
                                    output_extension_label(self.settings.output_type)
                                ))
                                .text_size(12)
                                .text_color(COLOR_TEXT_DISABLED);
                            });
                        });
                    });
            }
        });
    }
}

impl App for YatuApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.handle_host_events(ui);
        if self
            .tasks
            .iter()
            .any(|task| task.status == TaskStatus::Created)
        {
            self.schedule_pending(ui.waker());
        }

        ui.container(Style::column().fill().bg(COLOR_BACKGROUND))
            .children(|ui| {
                self.main_panel(ui);
                self.notice_panel(ui);
                ui.container(Style::column().w_fill().bg(Color::hex(0xffffff)))
                    .children(|ui| {
                        horizontal_rule(ui);
                        self.toolbar(ui);
                        horizontal_rule(ui);
                        self.basic_settings(ui);
                        self.more_settings(ui);
                    });
            });
    }

    fn update(&mut self, app: &mut AppControl<'_>) {
        self.process_completions();
        self.schedule_pending(app.waker());
        if app.windows().is_empty() {
            app.quit();
        }
    }
}

fn task_status_icon(status: TaskStatus) -> IconName {
    match status {
        TaskStatus::Created => IconName::Circle,
        TaskStatus::Processing => IconName::Refresh,
        TaskStatus::Done => IconName::Check,
        TaskStatus::LargerOutput => IconName::MinusCircle,
        TaskStatus::Error => IconName::Warning,
    }
}

fn task_status_color(status: TaskStatus) -> Color {
    match status {
        TaskStatus::Created | TaskStatus::Processing => COLOR_WAITING,
        TaskStatus::Done => COLOR_SUCCESS,
        TaskStatus::LargerOutput => COLOR_GRAY_ICON,
        TaskStatus::Error => COLOR_ERROR,
    }
}

fn task_result_color(status: TaskStatus) -> Color {
    match status {
        TaskStatus::Created | TaskStatus::Processing | TaskStatus::LargerOutput => {
            COLOR_TEXT_DISABLED
        }
        TaskStatus::Done => COLOR_TEXT,
        TaskStatus::Error => COLOR_ERROR,
    }
}

fn compressed_size_text(task: &ImageTask) -> String {
    match task.status {
        TaskStatus::Created | TaskStatus::Processing => "压缩中...".to_string(),
        TaskStatus::Done => {
            let output_size = task.compressed_file_size.unwrap_or_default();
            let saved = task.original_file_size.saturating_sub(output_size);
            let percent = if task.original_file_size == 0 {
                0.0
            } else {
                saved as f64 / task.original_file_size as f64 * 100.0
            };
            format!("{} · -{percent:.0}%", format_size(output_size))
        }
        TaskStatus::LargerOutput => "无法压缩".to_string(),
        TaskStatus::Error => "压缩失败".to_string(),
    }
}

fn file_size_level_to_kb(level: f64) -> f64 {
    let level = level.clamp(1.0, 7.0);
    let floor = level.floor() as usize;
    let ceil = level.ceil() as usize;
    if floor == ceil {
        return FILE_SIZE_MAP[floor].clamp(10.0, 1_000_000.0);
    }
    let result = FILE_SIZE_MAP[floor]
        + (level - floor as f64) * (FILE_SIZE_MAP[ceil] - FILE_SIZE_MAP[floor]);
    result.clamp(10.0, 1_000_000.0)
}

fn format_size(bytes: u64) -> String {
    const UNIT: f64 = 1024.0;
    let bytes = bytes as f64;
    if bytes < UNIT {
        format!("{bytes:.0} B")
    } else if bytes < UNIT * UNIT {
        format!("{:.0} KB", bytes / UNIT)
    } else {
        format!("{:.2} MB", bytes / UNIT / UNIT)
    }
}

fn parse_dimension(value: &str) -> Result<Option<u32>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }

    let value = value
        .parse::<u32>()
        .map_err(|_| "宽度和高度必须为 1 到 100000 的整数".to_string())?;
    if !(1..=100_000).contains(&value) {
        return Err("宽度和高度必须为 1 到 100000 的整数".to_string());
    }
    Ok(Some(value))
}

fn dimension_text(value: Option<u32>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn output_extension_label(output_type: OutputType) -> &'static str {
    match output_type {
        OutputType::Original | OutputType::Jpg => "jpg",
        OutputType::WebP => "webp",
        OutputType::Png => "png",
    }
}

fn horizontal_rule(ui: &mut Ui<'_>) {
    ui.container(Style::default().w_fill().h(1).bg(COLOR_BORDER))
        .children(|_| {});
}

fn app_theme() -> Theme {
    Theme {
        background: COLOR_BACKGROUND,
        foreground: COLOR_TEXT_SECONDARY,
        surface: Color::hex(0xffffff),
        muted: Color::hex(0xf2f3f5),
        muted_foreground: COLOR_TEXT_DISABLED,
        border: COLOR_BORDER,
        border_strong: Color::hex(0xcfcfd4),
        secondary: Color::hex(0xf2f3f5),
        secondary_foreground: COLOR_TEXT_SECONDARY,
        danger: COLOR_ERROR,
        danger_hover: Color::hex(0xe54747),
        danger_active: Color::hex(0xd33f3f),
        success: COLOR_SUCCESS,
        warning: Color::hex(0xd97706),
        radius_sm: 4.0,
        radius: 4.0,
        radius_lg: 4.0,
        control_height_sm: 24.0,
        control_height: 28.0,
        control_height_lg: 36.0,
        row_height: 28.0,
        spacing: 8.0,
        disabled_opacity: 0.4,
        ..Theme::light()
            .with_font_size(13.0)
            .with_accent(COLOR_PRIMARY)
    }
}

fn settings_path() -> Result<PathBuf, String> {
    dirs::config_dir()
        .map(|directory| directory.join("yatu").join("settings.json"))
        .ok_or_else(|| "无法获取配置目录".to_string())
}

fn save_settings(settings: &Settings) -> Result<(), String> {
    let path = settings_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败: {error}"))?;
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|error| format!("序列化设置失败: {error}"))?;
    std::fs::write(path, json).map_err(|error| format!("写入设置失败: {error}"))
}

fn load_settings() -> Result<Settings, String> {
    let path = settings_path()?;
    if !path.exists() {
        return Ok(Settings::default());
    }
    let json = std::fs::read_to_string(path).map_err(|error| format!("读取设置失败: {error}"))?;
    serde_json::from_str(&json).map_err(|error| format!("解析设置失败: {error}"))
}

fn open_path(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        return Command::new("explorer")
            .arg(path.as_os_str())
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string());
    }
    #[cfg(target_os = "macos")]
    {
        return Command::new("open")
            .arg(path.as_os_str())
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        return Command::new("xdg-open")
            .arg(path.as_os_str())
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string());
    }
    #[allow(unreachable_code)]
    Err("当前系统不支持打开文件夹".to_string())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|argument| argument == "--verify-vendor")
    {
        compress::verify_vendor().map_err(std::io::Error::other)?;
        return Ok(());
    }

    let icon = Bitmap::from_png(include_bytes!("../assets/icon.png"))?;
    cpui::run(
        Options::new("压图")
            .size(900, 700)
            .min_size(800, 600)
            .centered()
            .app_id("com.yatu.app")
            .icon(icon)
            .appearance(Appearance::Light)
            .text_scale(TextScale::Fixed(1.0))
            .theme(app_theme()),
        YatuApp::new(),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{file_size_level_to_kb, format_size};

    #[test]
    fn interpolates_file_size_levels() {
        assert_eq!(file_size_level_to_kb(1.0), 10.0);
        assert_eq!(file_size_level_to_kb(1.5), 55.0);
        assert_eq!(file_size_level_to_kb(7.0), 100_000.0);
    }

    #[test]
    fn clamps_file_size_levels() {
        assert_eq!(file_size_level_to_kb(0.0), 10.0);
        assert_eq!(file_size_level_to_kb(8.0), 100_000.0);
    }

    #[test]
    fn formats_sizes_for_display() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1024), "1 KB");
        assert_eq!(format_size(1_572_864), "1.50 MB");
    }
}
