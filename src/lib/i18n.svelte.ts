// Lightweight bilingual (zh / en) i18n. No external library: the app ships
// exactly two locales, so a flat dictionary and a Svelte reactive wrapper are
// enough. Components read `locale` from the store and call `t(key)` for every
// user-visible string.

export type Locale = "zh" | "en";

const dict = {
  header: {
    newNote: { zh: "新建便签", en: "New Note" },
    new: { zh: "新建", en: "New" },
    collapse: { zh: "收起", en: "Collapse" },
    collapseAria: { zh: "收起侧板", en: "Collapse panel" },
    settings: { zh: "设置", en: "Settings" },
  },
  search: {
    placeholder: { zh: "搜索…", en: "Search…" },
    ariaLabel: { zh: "搜索便签", en: "Search notes" },
  },
  noteList: {
    all: { zh: "全部", en: "All" },
    secret: { zh: "密钥", en: "Secrets" },
    link: { zh: "链接", en: "Links" },
    note: { zh: "随笔", en: "Notes" },
    excerpt: { zh: "摘录", en: "Excerpts" },
    cardFlow: { zh: "卡片流", en: "Cards" },
    timeline: { zh: "时间线", en: "Timeline" },
    todo: { zh: "待办", en: "Todos" },
    filterByCategory: { zh: "按分类筛选", en: "Filter by category" },
    viewToggle: { zh: "视图切换", en: "View toggle" },
    loading: { zh: "加载中…", en: "Loading…" },
    emptyHint: { zh: "还没有便签，点「新建」记下第一条。", en: "No notes yet. Click \"New\" to create one." },
    noMatch: { zh: "没有匹配的便签。", en: "No matching notes." },
    emptyCategory: { zh: "该分类下没有便签。", en: "No notes in this category." },
  },
  noteCard: {
    emptyNote: { zh: "（空便签）", en: "(empty note)" },
    excerpt: { zh: "摘录", en: "Excerpt" },
    copied: { zh: "已复制", en: "Copied" },
    copyFailed: { zh: "复制失败", en: "Copy failed" },
    duplicateBadge: { zh: "重复", en: "Duplicate" },
    duplicateTitle: { zh: "与其他便签内容重复", en: "Duplicate content with another note" },
    copyBody: { zh: "复制正文", en: "Copy body" },
    copy: { zh: "复制", en: "Copy" },
  },
  cardMenu: {
    more: { zh: "更多", en: "More" },
    moreAria: { zh: "更多操作", en: "More actions" },
    duplicateNote: { zh: "复制便签", en: "Duplicate note" },
    markExcerpt: { zh: "标记为摘录", en: "Mark as excerpt" },
    unmarkExcerpt: { zh: "取消摘录标记", en: "Unmark excerpt" },
    delete: { zh: "删除", en: "Delete" },
  },
  noteEditor: {
    back: { zh: "返回", en: "Back" },
    saving: { zh: "保存中…", en: "Saving…" },
    autoSave: { zh: "自动保存", en: "Auto-saved" },
    edit: { zh: "编辑", en: "Edit" },
    preview: { zh: "预览", en: "Preview" },
    todo: { zh: "待办", en: "Todo" },
    todoHint: { zh: "将选中行或当前行转为待办（Ctrl+Shift+T）", en: "Convert the selected or current line to a todo (Ctrl+Shift+T)" },
    editSource: { zh: "编辑来源", en: "Edit source" },
    clearSource: { zh: "清除来源", en: "Clear source" },
    sourceTitle: { zh: "来源标题", en: "Source title" },
    sourceUrl: { zh: "来源链接 https://…", en: "Source URL https://…" },
    saveSource: { zh: "保存来源", en: "Save source" },
    cancel: { zh: "取消", en: "Cancel" },
    bodyPlaceholder: { zh: "记点什么…", en: "Write something…" },
    updated: { zh: "更新于", en: "Updated" },
    openLinkFailed: { zh: "打开链接失败", en: "Failed to open link" },
  },
  settings: {
    title: { zh: "设置", en: "Settings" },
    back: { zh: "返回", en: "Back" },
    dataDir: { zh: "数据目录", en: "Data directory" },
    notSet: { zh: "未设置", en: "Not set" },
    loading: { zh: "读取中…", en: "Loading…" },
    changeDir: { zh: "更换数据目录 ›", en: "Change data directory ›" },
    scanning: { zh: "正在扫描…", en: "Scanning…" },
    noteCount: { zh: (n: number) => `新目录找到 ${n} 条便签`, en: (n: number) => `${n} notes found in new directory` },
    migrateWarn: { zh: "迁移会把当前的便签和附件复制到新目录，不会删除旧目录。", en: "Migration copies notes and attachments to the new directory. The old directory is not deleted." },
    migrating: { zh: "处理中…", en: "Processing…" },
    migrate: { zh: "迁移到新目录", en: "Migrate to new directory" },
    switchOnly: { zh: "仅切换", en: "Switch only" },
    cancel: { zh: "取消", en: "Cancel" },
    appearance: { zh: "外观", en: "Appearance" },
    appearanceGroup: { zh: "外观模式", en: "Appearance mode" },
    paletteGroup: { zh: "主题色", en: "Accent color" },
    paletteHint: { zh: "主题色应用于按钮、选中态和侧边把手", en: "Accent color applies to buttons, selection and the side handle" },
    hotkey: { zh: "全局热键", en: "Global hotkey" },
    hotkeyError: { zh: "需包含修饰键（Ctrl/Alt/Shift/Super）和至少一个按键", en: "Must include a modifier (Ctrl/Alt/Shift/Super) and at least one key" },
    hotkeyHint: { zh: "唤起面板并新建便签，例如 Ctrl+Alt+N", en: "Opens the panel and creates a note, e.g. Ctrl+Alt+N" },
    edge: { zh: "贴边方向", en: "Dock side" },
    edgeRight: { zh: "右侧", en: "Right" },
    edgeLeft: { zh: "左侧", en: "Left" },
    edgeHint: { zh: "收起后侧板停靠在屏幕的这一侧", en: "The panel docks to this side when collapsed" },
    collapseOnBlur: { zh: "失焦自动收起", en: "Collapse on blur" },
    collapseOnBlurHint: { zh: "点击其他窗口时自动收起为侧边把手", en: "Auto-collapse to the side handle when another window is focused" },
    alwaysOnTop: { zh: "始终置顶", en: "Always on top" },
    alwaysOnTopHint: { zh: "侧板始终显示在其他窗口上方", en: "The panel stays above other windows" },
    autostart: { zh: "开机启动", en: "Launch at login" },
    autostartHint: { zh: "登录系统后自动运行拾笺", en: "Automatically start the app when you log in" },
    captureSource: { zh: "捕获来源", en: "Capture source" },
    captureSourceHint: { zh: "新建便签时记录当前窗口与应用，并从剪贴板记住网页链接", en: "Record the active window and app for new notes, and remember web links from the clipboard" },
    cleanup: { zh: "清理重复", en: "Clean up duplicates" },
    cleanupAction: { zh: "查找并清理重复便签 ›", en: "Find and clean up duplicate notes ›" },
    cleanupHint: { zh: "内容相同或同步冲突的副本可批量清理，删除的便签进入回收站", en: "Batch-clean identical or sync-conflict copies; deleted notes go to trash" },
    save: { zh: "保存", en: "Save" },
    saving: { zh: "保存中…", en: "Saving…" },
    saved: { zh: "已保存", en: "Saved" },
    language: { zh: "语言", en: "Language" },
    openPickerFailed: { zh: (e: string) => `打开文件夹选择器失败：${e}`, en: (e: string) => `Failed to open folder picker: ${e}` },
    scanFailed: { zh: (e: string) => `扫描失败：${e}`, en: (e: string) => `Scan failed: ${e}` },
    migrated: { zh: "已迁移并切换到新目录", en: "Migrated and switched to new directory" },
    switched: { zh: "已切换到新目录", en: "Switched to new directory" },
    switchFailed: { zh: "切换数据目录失败", en: "Failed to switch data directory" },
  },
  onboarding: {
    logo: { zh: "便签", en: "Notes" },
    welcome: { zh: "欢迎使用拾笺", en: "Welcome to Shijian" },
    lead: { zh: "便签以 Markdown 文件保存在你选择的文件夹里，方便备份，也可以放进网盘同步。", en: "Notes are saved as Markdown files in a folder you choose, easy to back up and sync via cloud drives." },
    chooseDir: { zh: "选择数据目录", en: "Choose data directory" },
    recommend: { zh: (d: string) => `推荐使用 ${d}，已有的便签会自动出现在侧板里。`, en: (d: string) => `${d} is recommended. Existing notes will appear in the panel.` },
    defaultDir: { zh: "文档 / StickyNotes", en: "Documents / StickyNotes" },
    chooseFolder: { zh: "选择文件夹…", en: "Choose folder…" },
    useDefault: { zh: "使用默认目录", en: "Use default directory" },
    dataDir: { zh: "数据目录", en: "Data directory" },
    scanning: { zh: "正在扫描…", en: "Scanning…" },
    foundNotes: { zh: (n: number) => `找到 ${n} 条便签`, en: (n: number) => `${n} notes found` },
    noNotes: { zh: "没有找到便签", en: "No notes found" },
    syncWait: { zh: "如果这个文件夹正在从网盘同步，请等待同步完成后再刷新。", en: "If this folder is syncing from a cloud drive, wait for sync to finish before refreshing." },
    refresh: { zh: "刷新", en: "Refresh" },
    settingUp: { zh: "正在设置…", en: "Setting up…" },
    done: { zh: "完成", en: "Done" },
    reselect: { zh: "重新选择", en: "Reselect" },
    scanFailed: { zh: (e: string) => `扫描失败：${e}`, en: (e: string) => `Scan failed: ${e}` },
    openPickerFailed: { zh: (e: string) => `打开文件夹选择器失败：${e}`, en: (e: string) => `Failed to open folder picker: ${e}` },
  },
  cleanup: {
    title: { zh: "清理重复", en: "Clean up duplicates" },
    back: { zh: "返回", en: "Back" },
    refresh: { zh: "刷新", en: "Refresh" },
    checking: { zh: "检查中…", en: "Checking…" },
    noDuplicates: { zh: "没有发现重复笔记。", en: "No duplicate notes found." },
    keepNewest: { zh: "保留最新", en: "Keep newest" },
    keepOldest: { zh: "保留最早", en: "Keep oldest" },
    deleteSelected: { zh: "删除所选", en: "Delete selected" },
    keepAtLeastOne: { zh: "至少保留一条，不能全选。", en: "Keep at least one; cannot select all." },
  },
  duplicateBanner: {
    alreadySaved: { zh: (time: string, source: string) => source ? `这条 ${time} 已存过（${source}）` : `这条 ${time} 已存过`, en: (time: string, source: string) => source ? `${time} already saved (${source})` : `${time} already saved` },
    jump: { zh: "跳转", en: "Jump" },
    processing: { zh: "处理中…", en: "Processing…" },
    keep: { zh: "仍然保留", en: "Keep anyway" },
  },
  handle: {
    expand: { zh: "展开拾笺", en: "Expand Shijian" },
  },
  vault: {
    title: { zh: "保险箱", en: "Vault" },
    statusUnset: { zh: "尚未设置主密码", en: "Master password not set" },
    statusLocked: { zh: "已锁定", en: "Locked" },
    statusUnlocked: { zh: "已解锁", en: "Unlocked" },
    setupHint: { zh: "设置主密码后，敏感便签可以加密保存。", en: "Set a master password to store sensitive notes encrypted." },
    forgetWarning: { zh: "忘记密码将无法恢复任何加密便签，请自行离线备份密码。", en: "A forgotten password cannot be recovered. Keep a backup of it offline." },
    multipleConfigs: { zh: "检测到多个保险箱配置副本（可能来自网盘冲突），已使用最新的可解锁文件。", en: "Multiple vault configuration copies found (likely a cloud-sync conflict); the newest decryptable one is in use." },
    password: { zh: "主密码", en: "Master password" },
    confirmPassword: { zh: "确认主密码", en: "Confirm password" },
    setPassword: { zh: "设置主密码", en: "Set master password" },
    setting: { zh: "设置中…", en: "Setting…" },
    unlock: { zh: "解锁", en: "Unlock" },
    unlocking: { zh: "解锁中…", en: "Unlocking…" },
    unlockTitle: { zh: "解锁保险箱", en: "Unlock vault" },
    unlockHint: { zh: "输入主密码以查看加密便签。", en: "Enter the master password to view encrypted notes." },
    unlockFailed: { zh: "解锁失败", en: "Unlock failed" },
    lockNow: { zh: "立即锁定", en: "Lock now" },
    lockAction: { zh: "锁定保险箱", en: "Lock vault" },
    unlockAction: { zh: "解锁保险箱", en: "Unlock vault" },
    changePassword: { zh: "修改主密码", en: "Change master password" },
    oldPassword: { zh: "当前主密码", en: "Current password" },
    newPassword: { zh: "新主密码", en: "New password" },
    changeAction: { zh: "确认修改", en: "Change password" },
    changing: { zh: "修改中…", en: "Changing…" },
    changed: { zh: "主密码已修改", en: "Master password changed" },
    mismatch: { zh: "两次输入的密码不一致", en: "Passwords do not match" },
    tooShort: { zh: "主密码至少需要 8 个字符", en: "Use at least 8 characters" },
    autoLock: { zh: "自动锁定", en: "Auto-lock" },
    autoLockHint: { zh: "侧板收起后超过此时长自动锁定；面板展开时不锁定", en: "Locks after the panel has been collapsed this long; an expanded panel never locks" },
    minutes: { zh: (n: number) => `${n} 分钟`, en: (n: number) => `${n} min` },
    clipboardClear: { zh: "复制后清空剪贴板", en: "Clear clipboard after copy" },
    clipboardClearHint: { zh: "复制便签 30 秒后，若剪贴板内容未变则清空", en: "30 seconds after copying a note, clears the clipboard if its content is unchanged" },
    batch: { zh: "批量操作", en: "Batch actions" },
    batchEncrypt: { zh: "加密密钥类便签", en: "Encrypt secret notes" },
    batchDecrypt: { zh: "全部解密", en: "Decrypt all notes" },
    batchEncryptDone: { zh: (n: number, s: number) => `已加密 ${n} 条，跳过 ${s} 条`, en: (n: number, s: number) => `Encrypted ${n}, skipped ${s}` },
    batchDecryptDone: { zh: (n: number, s: number) => `已解密 ${n} 条，跳过 ${s} 条`, en: (n: number, s: number) => `Decrypted ${n}, skipped ${s}` },
    decryptConfirm: { zh: "解密会把正文恢复为明文存储，确认继续？", en: "Decrypting stores note bodies as plaintext again. Continue?" },
    confirm: { zh: "确认", en: "Confirm" },
    cancel: { zh: "取消", en: "Cancel" },
    masked: { zh: "••••••", en: "••••••" },
    lockedHint: { zh: "已锁定，点击解锁", en: "Locked — click to unlock" },
    unlockToEdit: { zh: "请先解锁保险箱", en: "Unlock the vault first" },
    encryptNote: { zh: "加密这条便签", en: "Encrypt this note" },
    decryptNote: { zh: "解密这条便签", en: "Decrypt this note" },
    encryptDone: { zh: "已加密", en: "Encrypted" },
    decryptDone: { zh: "已解密", en: "Decrypted" },
  },
  theme: {
    ink: { zh: "墨白", en: "Ink" },
    amber: { zh: "琥珀", en: "Amber" },
    forest: { zh: "苔绿", en: "Forest" },
    indigo: { zh: "靛蓝", en: "Indigo" },
    violet: { zh: "青莲", en: "Violet" },
    light: { zh: "浅色", en: "Light" },
    dark: { zh: "深色", en: "Dark" },
    system: { zh: "跟随系统", en: "System" },
  },
  color: {
    yellow: { zh: "黄", en: "Yellow" },
    green: { zh: "绿", en: "Green" },
    pink: { zh: "粉", en: "Pink" },
    purple: { zh: "紫", en: "Purple" },
    blue: { zh: "蓝", en: "Blue" },
    gray: { zh: "灰", en: "Gray" },
    charcoal: { zh: "深灰", en: "Charcoal" },
    noteColor: { zh: "便签颜色", en: "Note color" },
  },
  timeline: {
    today: { zh: "今天", en: "Today" },
    yesterday: { zh: "昨天", en: "Yesterday" },
    thisWeek: { zh: "本周", en: "This week" },
    thisMonth: { zh: "本月", en: "This month" },
    earlier: { zh: "更早", en: "Earlier" },
    duplicate: { zh: "重复", en: "Duplicate" },
    emptyNote: { zh: "（空便签）", en: "(empty note)" },
  },
  todo: {
    empty: { zh: "没有未完成的待办。", en: "No open todos." },
    complete: { zh: "完成", en: "Complete" },
    untitled: { zh: "（未命名待办）", en: "(untitled todo)" },
  },
  dup: {
    sameContent: { zh: "内容相同", en: "Same content" },
    syncConflict: { zh: "同步冲突副本", en: "Sync conflict copies" },
    duplicate: { zh: "重复", en: "Duplicate" },
  },
  page: {
    loading: { zh: "加载中…", en: "Loading…" },
  },
  ai: {
    open: { zh: "AI 助手", en: "AI assistant" },
    title: { zh: "AI 助手", en: "AI Assistant" },
    back: { zh: "返回", en: "Back" },
    clear: { zh: "清空对话", en: "Clear chat" },
    context: { zh: "附加上下文", en: "Context" },
    contextNote: { zh: "当前便签", en: "This note" },
    contextSearch: { zh: "搜索结果", en: "Search results" },
    contextNone: { zh: "不附带", en: "None" },
    contextSearchCount: { zh: (n: number) => `已附带 ${n} 条`, en: (n: number) => `${n} attached` },
    refreshContext: { zh: "刷新", en: "Refresh" },
    contextReset: { zh: "切换上下文会清空当前对话，开始新对话？", en: "Switching context clears this chat. Start a new one?" },
    empty: { zh: "向 AI 提问，或先整理当前便签。", en: "Ask the assistant, or organize the current note first." },
    placeholder: { zh: "问点什么…（Enter 发送，Shift+Enter 换行）", en: "Ask something… (Enter sends, Shift+Enter adds a line)" },
    send: { zh: "发送", en: "Send" },
    generating: { zh: "生成中…", en: "Generating…" },
    notConfigured: { zh: "AI 助手尚未启用，请先在设置中配置。", en: "AI assistant is not enabled. Configure it in Settings first." },
    notReady: { zh: "AI 助手尚未就绪，请在设置中检查 API Key 与模型。", en: "AI assistant is not ready. Check its API key and model in Settings." },
    goSettings: { zh: "去设置", en: "Open settings" },
    locked: { zh: "保险箱已锁定，解锁后才能使用 AI 助手。", en: "The vault is locked. Unlock it to use the AI assistant." },
    unlockHint: { zh: "解锁后可继续使用。", en: "Unlock the vault to continue." },
    noticeTitle: { zh: "发送前请注意", en: "Before you send" },
    noticeBody: { zh: (provider: string) => `对话内容会发送给 ${provider} 服务商，请不要发送敏感信息。`, en: (provider: string) => `Your messages will be sent to ${provider}. Avoid sharing sensitive information.` },
    noticeConfirm: { zh: "同意并发送", en: "Agree and send" },
    noticeCancel: { zh: "取消", en: "Cancel" },
    summarize: { zh: "整理归纳", en: "Summarize" },
    extractTodos: { zh: "提取待办", en: "Extract todos" },
    resultSummary: { zh: "摘要", en: "Summary" },
    resultKeywords: { zh: "关键词", en: "Keywords" },
    resultTodos: { zh: "待办", en: "Todos" },
    usage: { zh: (prompt: number, completion: number) => `用量：${prompt} / ${completion} tokens`, en: (prompt: number, completion: number) => `Usage: ${prompt} / ${completion} tokens` },
    skippedEncrypted: { zh: "部分加密便签已跳过。", en: "Some encrypted notes were skipped." },
    truncated: { zh: "上下文过长，已截断。", en: "Context was truncated." },
    saveCard: { zh: "存为卡片", en: "Save as card" },
    append: { zh: "追加到便签", en: "Append to note" },
    ignore: { zh: "忽略", en: "Ignore" },
    parseFailed: { zh: "未能解析为结构化结果，以下是原始回复：", en: "Could not parse a structured result. Raw reply:" },
    resultStale: { zh: "此结果来自另一条便签，无法追加。", en: "This result came from another note and can no longer be applied." },
    savedCard: { zh: "已存为卡片", en: "Saved as a card" },
    appended: { zh: "已追加到便签", en: "Appended to the note" },
    confirm: { zh: "确认", en: "Confirm" },
    cancel: { zh: "取消", en: "Cancel" },
  },
  ipc: {
    pickDirTitle: { zh: "选择数据目录", en: "Choose data directory" },
  },
  locale: {
    zh: { zh: "中文", en: "Chinese" },
    en: { zh: "English", en: "English" },
  },
} as const;

type DictLeaf = { zh: string | ((...args: never[]) => string); en: string | ((...args: never[]) => string) };

function resolve(obj: unknown, path: string): DictLeaf | null {
  let cur: unknown = obj;
  for (const key of path.split(".")) {
    if (cur == null || typeof cur !== "object") return null;
    cur = (cur as Record<string, unknown>)[key];
  }
  return cur as DictLeaf | null;
}

/** The current UI locale. Reactive (Svelte 5 $state). Read `.current`. */
export const locale = $state<{ current: Locale }>({ current: "zh" });

/** Set the locale and update `<html lang>`. Does not persist (settings does). */
export function setLocale(next: Locale): void {
  locale.current = next;
  if (typeof document !== "undefined") {
    document.documentElement.lang = next === "zh" ? "zh-CN" : "en";
  }
}

/** Look up a translation. Supports string values and functions (for interpolation). */
export function t(path: string, ...args: unknown[]): string {
  const leaf = resolve(dict, path);
  if (!leaf) return path;
  const value = leaf[locale.current];
  if (typeof value === "function") return (value as (...a: unknown[]) => string)(...args);
  return value as string;
}

/** Detect the user's preferred locale from the OS. Falls back to "zh". */
export function detectLocale(): Locale {
  if (typeof navigator === "undefined") return "zh";
  const lang = navigator.language;
  return lang.startsWith("zh") ? "zh" : "en";
}
