// Turning a backend error into something a person can act on.
//
// The backend speaks Chinese (it is the app's own language) and mixes in raw
// OS and network errors. On an English installation that produced screens like
// "Connection failed: 请求失败（https://api.deepseek.com/v1/chat/completions）：
// error sending request ... connection timed out" — a log line, not a message.
//
// This module recognises the errors the backend actually returns and maps them
// to a translation key. Anything unknown keeps its original text, because a
// precise unknown error beats a vague translation.

import { t, type TranslationKey } from "./i18n.svelte";

/**
 * Backend error → i18n key.
 *
 * The key is matched as a substring of the backend message, so a message that
 * carries extra context still lands on the right sentence.
 */
const PATTERNS: Array<[string, TranslationKey]> = [
  ["保险箱已锁定", "error.vaultLocked"],
  ["尚未设置保险箱密码", "error.vaultNotConfigured"],
  ["密码错误", "error.wrongPassword"],
  ["数据已损坏", "error.corrupt"],
  ["缺少 API key", "error.noKey"],
  ["服务商或接口地址已变更", "error.providerMismatch"],
  ["请求超时", "error.timeout"],
  ["请求失败", "error.requestFailed"],
  ["服务端出错", "error.serverError"],
  ["返回格式无效", "error.badReply"],
  ["AI 已关闭", "error.aiDisabled"],
  ["请先确认内容外发提示", "error.noticeRequired"],
  ["请先确认语义索引的外发提示", "error.noticeRequired"],
  ["该便签已加密", "error.encryptedNote"],
  ["该便签被标记为密钥", "error.secretNote"],
  ["保险箱已锁定，无法将 AI 结果保存为加密卡片", "error.vaultLocked"],
  ["主密码至少需要", "error.passwordTooShort"],
  ["热键格式无效", "error.badHotkey"],
  ["数据目录不能为空", "error.emptyDataDir"],
  ["不能把数据目录迁移到它自己", "error.migrationSelf"],
  ["目标目录已有另一套保险箱密码", "error.migrationVault"],
  ["创建数据目录失败", "error.dataDirFailed"],
  ["迁移便签失败", "error.migrationFailed"],
  ["无法删除便签（移入回收站失败）", "error.deleteFailed"],
  ["写入剪贴板失败", "error.clipboardFailed"],
  // 剪贴板插件（arboard）在剪贴板为空或只有图片/文件时抛出的原始英文错误。
  ["clipboard contents were not available", "error.clipboardEmpty"],
  ["未知的分类", "error.badCategory"],
  ["未知的模板", "error.badTemplate"],
  ["不支持的加密算法", "error.badAlgorithm"],
  ["不支持的加密版本", "error.badAlgorithm"],
  ["加密便签标识无效", "error.badNoteId"],
  ["该便签内容为空", "error.emptyNote"],
  ["便签过长", "error.noteTooLong"],
  ["便签在打开后已被外部修改", "error.staleNote"],
  ["该操作只能在主面板执行", "error.mainOnly"],
  ["密钥轮换未完成", "error.rekeyIncomplete"],
  ["此保险箱绑定了恢复密钥", "error.recoveryKeyRequired"],
  ["恢复密钥不正确", "error.wrongRecoveryKey"],
  ["设置文件损坏且无法恢复数据目录", "error.settingsCorrupt"],
  ["设置文件这次没能读出来", "error.settingsUnreadable"],
  ["嵌入配置已变更", "error.embeddingChanged"],
  ["工作窗只能保存当前便签", "error.workWindowOnly"],
  ["恢复密钥不能为空", "error.recoveryKeyEmpty"],
  ["检查目标保险箱失败", "error.targetVaultCheck"],
  ["未知的数据目录模式", "error.badDataDirMode"],
  ["翻译结果段落数不一致", "error.translateParagraphMismatch"],
  ["翻译目标无效", "error.badTranslateTarget"],
  ["没有可翻译的正文", "error.nothingToTranslate"],
  ["请输入 API key", "error.noKey"],
  ["未知的 AI 角色", "error.unknownAiRole"],
  ["附件路径不安全", "error.unsafeAttachment"],
  ["不支持的图片格式", "error.badImageFormat"],
  ["加密附件失败", "error.attachmentEncryptFailed"],
  ["解密附件失败", "error.attachmentDecryptFailed"],
  ["附件过大", "error.attachmentTooLarge"],
  ["附件密文格式无效", "error.badAttachmentCipher"],
  ["加密便签失败", "error.noteEncryptFailed"],
  ["解密便签失败", "error.noteDecryptFailed"],
  ["加密便签缺少 crypto 参数", "error.noteDecryptFailed"],
  ["历史版本不存在", "error.versionMissing"],
  ["便签标识无效", "error.badNoteId"],
  ["便签内容为空", "error.emptyNote"],
  ["front matter 解析失败", "error.frontMatterInvalid"],
  ["找不到这个文件", "error.sntFileNotFound"],
  ["没找到 Windows 便笺的数据库", "error.sntDatabaseNotFound"],
  ["完整性校验未通过", "error.sntChecksumFailed"],
  ["复制便笺数据库失败", "error.sntCopyFailed"],
];

/**
 * Translates a backend error message when it is one of the known ones.
 *
 * The original text is kept as a fallback, so nothing ever becomes more
 * confusing than it was.
 */
export function describeBackendError(message: string): string {
  for (const [needle, key] of PATTERNS) {
    if (message.includes(needle)) {
      return t(key);
    }
  }
  return message;
}
