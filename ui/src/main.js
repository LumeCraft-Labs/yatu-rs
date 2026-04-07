const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

// ====== 状态 ======
const state = {
  tasks: [],
  settings: {
    width: null,
    height: null,
    keepRatio: true,
    ratioType: "stretch",
    compressKind: "compressLevel",
    expectLevel: 3,
    expectFileSizeLevel: 2.0,
    expandMoreSettings: false,
    outputType: "original",
    outputDirKind: "original",
    outputDir: null,
    outputSuffix: "-yatu",
  },
  isDragging: false,
  processing: 0,
};

// ====== 文件大小等级 → KB ======
const FILE_SIZE_MAP = [0, 10, 100, 500, 1000, 2000, 5000, 100000];

function fileSizeLevelToKB(level) {
  level = Math.max(1, Math.min(7, level));
  const floor = Math.floor(level);
  const ceil = Math.ceil(level);
  if (floor === ceil) return Math.max(10, Math.min(1000000, FILE_SIZE_MAP[floor]));
  const result = FILE_SIZE_MAP[floor] + (level - floor) * (FILE_SIZE_MAP[ceil] - FILE_SIZE_MAP[floor]);
  return Math.max(10, Math.min(1000000, result));
}

// ====== 文件大小格式化 ======
function formatSize(bytes) {
  const unit = 1024;
  if (bytes < unit) return `${bytes}B`;
  if (bytes < unit * unit) return `${Math.round(bytes / unit)}KB`;
  return `${(bytes / unit / unit).toFixed(2)}MB`;
}

// ====== DOM 元素缓存 ======
const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => document.querySelectorAll(sel);

// ====== 初始化 ======
async function init() {
  // 加载设置
  try {
    const saved = await invoke("load_settings");
    Object.assign(state.settings, saved);
  } catch (e) {
    console.warn("加载设置失败:", e);
  }

  applySettingsToUI();
  bindEvents();
  setupDragDrop();
  updateUI();
}

// ====== 设置同步到 UI ======
function applySettingsToUI() {
  const s = state.settings;

  // 尺寸
  $("#input-width").value = s.width || "";
  $("#input-height").value = s.height || "";
  $("#input-width").placeholder = s.keepRatio ? "自动" : "默认";
  $("#input-height").placeholder = s.keepRatio ? "自动" : "默认";
  $("#check-keep-ratio").checked = s.keepRatio;
  $("#ratio-type-group").classList.toggle("hidden", s.keepRatio);
  document.querySelector(`input[name="ratioType"][value="${s.ratioType}"]`).checked = true;

  // 压缩
  document.querySelector(`input[name="compressKind"][value="${s.compressKind}"]`).checked = true;
  $("#slider-level").value = s.expectLevel;
  $("#slider-filesize").value = s.expectFileSizeLevel;
  toggleCompressMode(s.compressKind);

  // 更多设置
  document.querySelector(`input[name="outputType"][value="${s.outputType}"]`).checked = true;
  document.querySelector(`input[name="outputDirKind"][value="${s.outputDirKind}"]`).checked = true;
  $("#input-suffix").value = s.outputSuffix;
  updateSuffixPreview();

  if (s.outputDirKind === "custom") {
    $("#custom-dir-row").classList.remove("hidden");
    if (s.outputDir) $("#input-custom-dir").value = s.outputDir;
  }

  if (s.outputDirKind === "override") {
    $("#suffix-row").classList.add("hidden");
  }

  if (s.expandMoreSettings) {
    toggleMoreSettings(true);
  }
}

// ====== 绑定事件 ======
function bindEvents() {
  // 添加图片
  $("#btn-add").addEventListener("click", addFiles);

  // 清空列表
  $("#btn-clear").addEventListener("click", () => {
    state.tasks = [];
    updateUI();
  });

  // 再次压缩
  $("#btn-redo").addEventListener("click", redoAll);

  // 尺寸输入
  $("#input-width").addEventListener("change", (e) => {
    const val = parseInt(e.target.value) || null;
    state.settings.width = val;
    if (state.settings.keepRatio && val) {
      state.settings.height = null;
      $("#input-height").value = "";
    }
    saveSettings();
  });

  $("#input-height").addEventListener("change", (e) => {
    const val = parseInt(e.target.value) || null;
    state.settings.height = val;
    if (state.settings.keepRatio && val) {
      state.settings.width = null;
      $("#input-width").value = "";
    }
    saveSettings();
  });

  // 保持宽高比
  $("#check-keep-ratio").addEventListener("change", (e) => {
    state.settings.keepRatio = e.target.checked;
    $("#ratio-type-group").classList.toggle("hidden", e.target.checked);
    const ph = e.target.checked ? "自动" : "默认";
    $("#input-width").placeholder = ph;
    $("#input-height").placeholder = ph;
    saveSettings();
  });

  // 缩放模式
  $$('input[name="ratioType"]').forEach((el) => {
    el.addEventListener("change", (e) => {
      state.settings.ratioType = e.target.value;
      saveSettings();
    });
  });

  // 压缩模式
  $$('input[name="compressKind"]').forEach((el) => {
    el.addEventListener("change", (e) => {
      state.settings.compressKind = e.target.value;
      toggleCompressMode(e.target.value);
      saveSettings();
    });
  });

  // 压缩强度滑块
  $("#slider-level").addEventListener("input", (e) => {
    state.settings.expectLevel = parseInt(e.target.value);
  });
  $("#slider-level").addEventListener("change", () => saveSettings());

  // 文件大小滑块
  $("#slider-filesize").addEventListener("input", (e) => {
    state.settings.expectFileSizeLevel = parseFloat(e.target.value);
  });
  $("#slider-filesize").addEventListener("change", () => saveSettings());

  // 更多设置切换
  $("#btn-toggle-more").addEventListener("click", () => {
    const expanded = !state.settings.expandMoreSettings;
    toggleMoreSettings(expanded);
    state.settings.expandMoreSettings = expanded;
    saveSettings();
  });

  // 目标格式
  $$('input[name="outputType"]').forEach((el) => {
    el.addEventListener("change", (e) => {
      state.settings.outputType = e.target.value;
      saveSettings();
    });
  });

  // 保存路径
  $$('input[name="outputDirKind"]').forEach((el) => {
    el.addEventListener("change", (e) => {
      state.settings.outputDirKind = e.target.value;
      $("#custom-dir-row").classList.toggle("hidden", e.target.value !== "custom");
      $("#suffix-row").classList.toggle("hidden", e.target.value === "override");
      saveSettings();
    });
  });

  // 自定义目录选择
  $("#input-custom-dir").addEventListener("click", async () => {
    const selected = await invoke("select_directory");
    if (selected) {
      state.settings.outputDir = selected;
      $("#input-custom-dir").value = selected;
      saveSettings();
    }
  });

  // 文件后缀
  $("#input-suffix").addEventListener("input", (e) => {
    state.settings.outputSuffix = e.target.value;
    updateSuffixPreview();
  });
  $("#input-suffix").addEventListener("change", () => saveSettings());
}

// ====== 拖放事件 ======
function showOverlay() {
  $("#drag-overlay").classList.remove("hidden");
}

function hideOverlay() {
  $("#drag-overlay").classList.add("hidden");
}

function setupDragDrop() {
  let dragCounter = 0;

  listen("tauri://drag-enter", () => {
    dragCounter++;
    if (dragCounter === 1) {
      state.isDragging = true;
      showOverlay();
    }
  });

  listen("tauri://drag-leave", () => {
    dragCounter--;
    if (dragCounter <= 0) {
      dragCounter = 0;
      state.isDragging = false;
      hideOverlay();
    }
  });

  listen("tauri://drag-drop", (event) => {
    dragCounter = 0;
    state.isDragging = false;
    hideOverlay();

    const paths = event.payload.paths || [];
    if (paths.length > 0) {
      // 过滤图片扩展名
      const imagePaths = paths.filter((p) => {
        const ext = p.split(".").pop().toLowerCase();
        return ["jpg", "jpeg", "png", "gif", "svg"].includes(ext);
      });
      if (imagePaths.length > 0) {
        addTasks(imagePaths);
      }
    }
  });

  console.log("[setupDragDrop] 拖放事件已注册");
}

// ====== 添加文件 ======
async function addFiles() {
  const paths = await invoke("select_files");
  if (paths && paths.length > 0) {
    addTasks(paths);
  }
}

// ====== 添加任务 ======
async function addTasks(paths) {
  for (const filePath of paths) {
    // 避免重复
    if (state.tasks.some((t) => t.originalFilePath === filePath)) continue;

    let fileSize = 0;
    try {
      fileSize = await invoke("get_file_size", { path: filePath });
    } catch { /* ignore */ }

    const task = {
      uuid: crypto.randomUUID(),
      status: "created",
      originalFilePath: filePath,
      originalFileSize: fileSize,
      compressedFilePath: null,
      compressedFileSize: null,
    };

    state.tasks.push(task);
  }

  updateUI();
  processQueue();
}

// ====== 任务队列处理 ======
async function processQueue() {
  const pending = state.tasks.filter((t) => t.status === "created");
  if (pending.length === 0) return;

  const cpuCount = navigator.hardwareConcurrency || 4;
  const maxConcurrency = Math.max(1, cpuCount - 1);

  const promises = [];
  for (const task of pending) {
    if (state.processing >= maxConcurrency) {
      await Promise.race(promises);
    }

    task.status = "processing";
    state.processing++;
    renderTaskRow(task);

    const p = compressTask(task).finally(() => {
      state.processing--;
      const idx = promises.indexOf(p);
      if (idx >= 0) promises.splice(idx, 1);
    });
    promises.push(p);
  }

  await Promise.all(promises);
}

// ====== 执行单个压缩任务 ======
async function compressTask(task) {
  try {
    const s = state.settings;
    const fileDir = await invoke("get_file_dir", { path: task.originalFilePath });
    const filename = await invoke("get_filename", { path: task.originalFilePath });

    // 组装请求
    const request = {
      uuid: task.uuid,
      input: task.originalFilePath,
      width: s.width || null,
      height: s.height || null,
      keepRatio: s.keepRatio,
      ratioType: s.ratioType,
      level: s.compressKind === "compressLevel" ? s.expectLevel : null,
      maxFileSize: s.compressKind === "fileSize" ? fileSizeLevelToKB(s.expectFileSizeLevel) : null,
      outputDir: s.outputDirKind === "custom" && s.outputDir ? s.outputDir : fileDir,
      outputFilename: filename,
      outputFileType: s.outputType,
      outputSuffix: s.outputDirKind === "override" ? "" : s.outputSuffix,
    };

    const result = await invoke("compress_task", { request });

    task.status = "done";
    task.compressedFilePath = result.outputFilePath;
    task.compressedFileSize = result.outputFileSize;
  } catch (error) {
    const errMsg = typeof error === "string" ? error : error.message || "unknown";
    if (errMsg.includes("output_file_larger")) {
      task.status = "largerOutput";
    } else {
      task.status = "error";
    }
  }

  renderTaskRow(task);
  updateToolbarState();
}

// ====== 再次压缩 ======
async function redoAll() {
  for (const task of state.tasks) {
    task.status = "created";
    task.compressedFilePath = null;
    task.compressedFileSize = null;
  }
  updateUI();
  processQueue();
}

// ====== UI 渲染 ======
function updateUI() {
  const hasTasks = state.tasks.length > 0;
  $("#dnd-placeholder").classList.toggle("hidden", hasTasks);
  $("#file-list").classList.toggle("hidden", !hasTasks);
  updateToolbarState();

  if (hasTasks) {
    renderFileList();
  }
}

function updateToolbarState() {
  const hasTasks = state.tasks.length > 0;
  $("#btn-clear").disabled = !hasTasks;
  $("#btn-redo").disabled = !hasTasks;
}

function renderFileList() {
  const tbody = $("#file-list-body");
  tbody.innerHTML = "";
  for (const task of state.tasks) {
    const tr = createTaskRow(task);
    tbody.appendChild(tr);
  }
}

function createTaskRow(task) {
  const tr = document.createElement("tr");
  tr.id = `task-${task.uuid}`;

  // 状态列
  const tdStatus = document.createElement("td");
  tdStatus.className = "col-status";
  tdStatus.innerHTML = getStatusIcon(task.status);

  // 文件名列
  const tdFilename = document.createElement("td");
  tdFilename.className = "col-filename";
  tdFilename.innerHTML = `
    <div class="filename-cell">
      <span class="filename-text" title="${escapeHtml(task.originalFilePath)}">${escapeHtml(task.originalFilePath)}</span>
      <button class="btn-folder" title="打开文件夹" data-path="${escapeHtml(task.compressedFilePath || task.originalFilePath)}">
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
          <path d="M22 19a2 2 0 01-2 2H4a2 2 0 01-2-2V5a2 2 0 012-2h5l2 3h9a2 2 0 012 2z"/>
        </svg>
      </button>
    </div>
  `;

  // 原始大小列
  const tdOriginal = document.createElement("td");
  tdOriginal.className = "col-original";
  tdOriginal.textContent = formatSize(task.originalFileSize);

  // 压缩后大小列
  const tdCompressed = document.createElement("td");
  tdCompressed.className = "col-compressed";
  tdCompressed.innerHTML = getCompressedInfo(task);

  tr.append(tdStatus, tdFilename, tdOriginal, tdCompressed);

  // 文件夹按钮事件
  const folderBtn = tdFilename.querySelector(".btn-folder");
  folderBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    const path = folderBtn.dataset.path;
    invoke("open_in_explorer", { path });
  });

  return tr;
}

function renderTaskRow(task) {
  const existing = document.getElementById(`task-${task.uuid}`);
  if (!existing) return;

  const newRow = createTaskRow(task);
  existing.replaceWith(newRow);
}

// ====== 状态图标 SVG ======
function getStatusIcon(status) {
  switch (status) {
    case "created":
      return `<span class="status-icon"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="#4F95FF" stroke-width="2"><circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/></svg></span>`;
    case "processing":
      return `<span class="status-icon"><svg width="20" height="20" viewBox="0 0 66 66" class="icon-loading"><circle cx="33" cy="33" r="30" fill="none" stroke="#4285F4" stroke-width="6" stroke-linecap="round"/></svg></span>`;
    case "done":
      return `<span class="status-icon"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="#31B91B" stroke-width="2"><path d="M22 11.08V12a10 10 0 11-5.93-9.14"/><polyline points="22 4 12 14.01 9 11.01"/></svg></span>`;
    case "error":
      return `<span class="status-icon"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="#F45555" stroke-width="2"><circle cx="12" cy="12" r="10"/><line x1="15" y1="9" x2="9" y2="15"/><line x1="9" y1="9" x2="15" y2="15"/></svg></span>`;
    case "largerOutput":
      return `<span class="status-icon"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="#969696" stroke-width="2"><path d="M22 11.08V12a10 10 0 11-5.93-9.14"/><polyline points="22 4 12 14.01 9 11.01"/></svg></span>`;
    default:
      return "";
  }
}

function getCompressedInfo(task) {
  switch (task.status) {
    case "created":
    case "processing":
      return `<span class="compress-processing">压缩中...</span>`;
    case "done": {
      const rate = Math.round(
        ((task.originalFileSize - task.compressedFileSize) / task.originalFileSize) * 100
      );
      return `<span class="compressed-info">
        <span>${formatSize(task.compressedFileSize)}</span>
        <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="#31B91B" stroke-width="2"><polyline points="6 9 12 15 18 9"/></svg>
        <span class="compress-rate">${rate}%</span>
      </span>`;
    }
    case "error":
      return `<span class="compress-error">压缩失败</span>`;
    case "largerOutput":
      return `<span class="compress-larger" title="以当前的压缩设置，该图片无法压缩到更小，请尝试调整设置。">无法压缩</span>`;
    default:
      return "";
  }
}

// ====== 辅助函数 ======
function escapeHtml(str) {
  if (!str) return "";
  const div = document.createElement("div");
  div.textContent = str;
  return div.innerHTML;
}

function toggleCompressMode(mode) {
  $("#compress-level-slider").classList.toggle("hidden", mode !== "compressLevel");
  $("#file-size-slider").classList.toggle("hidden", mode !== "fileSize");
}

function toggleMoreSettings(expanded) {
  const panel = $("#more-settings");
  const btn = $("#btn-toggle-more");
  const text = $("#toggle-more-text");

  if (expanded) {
    panel.classList.remove("collapsed");
    btn.classList.add("expanded");
    text.textContent = "收起更多设置";
  } else {
    panel.classList.add("collapsed");
    btn.classList.remove("expanded");
    text.textContent = "显示更多设置";
  }
}

function updateSuffixPreview() {
  const suffix = state.settings.outputSuffix;
  $("#suffix-highlight").textContent = suffix;
}

async function saveSettings() {
  try {
    await invoke("save_settings", { settings: state.settings });
  } catch (e) {
    console.warn("保存设置失败:", e);
  }
}

// ====== 启动 ======
document.addEventListener("DOMContentLoaded", () => {
  if (window.__TAURI__) {
    init();
  } else {
    console.log("Tauri API 不可用，仅 UI 预览模式");
    bindEvents();
    updateUI();
  }
});
