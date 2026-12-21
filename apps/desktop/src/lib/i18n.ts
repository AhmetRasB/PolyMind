// Tiny i18n. `t(key, vars)` reads the current language; `useT()` re-renders on language change.
// Unknown keys return the key itself. Placeholders: {name}.
import { create } from "zustand";

export type Lang = "tr" | "en";

export const useLang = create<{ lang: Lang; setLang: (l: Lang) => void }>((set) => ({
  lang: (typeof localStorage !== "undefined" && (localStorage.getItem("pm.lang") as Lang)) || "tr",
  setLang: (lang) => {
    try { localStorage.setItem("pm.lang", lang); } catch { /* ignore */ }
    set({ lang });
  },
}));

type Dict = Record<string, string>;

const tr: Dict = {
  // common
  "common.save": "Kaydet", "common.cancel": "İptal", "common.close": "Kapat", "common.delete": "Sil", "common.edit": "Düzenle",
  "common.add": "Ekle", "common.remove": "Kaldır", "common.search": "Ara", "common.loading": "Yükleniyor…", "common.copy": "Kopyala",
  "common.copied": "Kopyalandı", "common.confirm": "Onayla", "common.back": "Geri", "common.next": "İleri", "common.refresh": "Yenile",
  "common.enable": "Etkinleştir", "common.disable": "Devre dışı", "common.enabled": "Etkin", "common.disabled": "Kapalı", "common.free": "Ücretsiz",
  "common.local": "Yerel", "common.none": "Yok", "common.all": "Tümü", "common.yes": "Evet", "common.no": "Hayır", "common.open": "Aç",
  "common.retry": "Yeniden dene", "common.test": "Test et", "common.install": "Kur", "common.import": "İçe aktar", "common.export": "Dışa aktar",
  "common.name": "Ad", "common.description": "Açıklama", "common.status": "Durum", "common.error": "Hata", "common.running": "Çalışıyor",
  "common.stopped": "Durdu", "common.apply": "Uygula", "common.reset": "Sıfırla", "common.more": "Daha fazla", "common.empty": "Boş",
  "common.today": "Bugün", "common.yesterday": "Dün", "common.now": "şimdi", "common.docs": "Belgeler", "common.getKey": "Anahtar al",
  "common.requests": "istek", "common.tokens": "token", "common.model": "Model", "common.provider": "Sağlayıcı", "common.default": "Varsayılan",
  // nav / views
  "nav.chat": "Sohbet", "nav.models": "Modeller", "nav.mcp": "MCP", "nav.media": "Medya Stüdyosu", "nav.analytics": "Analitik",
  "nav.automations": "Otomasyonlar", "nav.settings": "Ayarlar",
  // sidebar
  "sidebar.newChat": "Yeni sohbet", "sidebar.search": "Mesajlarda ara…", "sidebar.openFolder": "Klasör aç…", "sidebar.projects": "Projeler",
  "sidebar.noProject": "Klasörsüz sohbetler", "sidebar.pinned": "Sabitlenenler", "sidebar.noResults": "Sonuç yok", "sidebar.showArchived": "Arşivi göster",
  "sidebar.hideArchived": "Arşivi gizle", "sidebar.empty": "Henüz sohbet yok", "sidebar.collapse": "Kenar çubuğunu daralt", "sidebar.expand": "Kenar çubuğunu aç",
  "session.rename": "Yeniden adlandır", "session.pin": "Sabitle", "session.unpin": "Sabitlemeyi kaldır", "session.archive": "Arşivle",
  "session.unarchive": "Arşivden çıkar", "session.delete": "Sil", "session.deleteTitle": "Sohbet silinsin mi?",
  "session.deleteBody": "“{title}” ve tüm alt sohbetleri kalıcı olarak silinecek.", "session.untitled": "Yeni sohbet",
  "session.kind.chat": "Sohbet", "session.kind.sub_chat": "Alt sohbet", "session.kind.sub_agent": "Alt ajan", "session.kind.compare": "Karşılaştırma",
  "session.kind.team": "Ekip", "session.openProject": "Klasörü değiştir", "session.removeProject": "Projeyi listeden kaldır",
  // header / chat
  "chat.fork": "Çatalla (fork)", "chat.compare": "Modelleri karşılaştır", "chat.team": "Ekip çalıştır", "chat.rightPanel": "Yan paneli aç/kapat",
  "chat.mode.plan": "Plan", "chat.mode.act": "Eylem", "chat.mode.planHint": "Plan modu: yalnızca okur ve plan yapar (Shift+Tab)",
  "chat.mode.actHint": "Eylem modu: dosya düzenler ve komut çalıştırır (Shift+Tab)", "chat.jumpLatest": "Son mesaja git",
  "chat.showEarlier": "Önceki {n} mesajı göster", "chat.regenerate": "Yeniden üret", "chat.edit": "Düzenle ve yeniden gönder",
  "chat.resend": "Gönder", "chat.thinking": "Düşünüyor", "chat.thought": "Düşünce", "chat.copyMessage": "Mesajı kopyala",
  "chat.forkHere": "Buradan çatalla", "chat.subAgent": "Alt ajan", "chat.openChild": "Alt sohbeti aç", "chat.fallback": "Model değişti: {from} → {to}",
  "chat.checkpoint": "Kontrol noktası", "chat.filesChanged": "{n} dosya değişti", "chat.compareChanges": "Karşılaştır", "chat.restore": "Geri yükle",
  "chat.restore.files": "Yalnızca dosyalar", "chat.restore.task": "Yalnızca görev (sohbet)", "chat.restore.both": "Dosyalar ve görev",
  "chat.restored": "Kontrol noktası geri yüklendi", "chat.runError": "Çalıştırma başarısız", "chat.cancelled": "Çalıştırma durduruldu",
  "chat.input": "Girdi", "chat.output": "Çıktı", "chat.noOutput": "(çıktı yok)", "chat.running": "çalışıyor", "chat.cost": "Maliyet", "chat.tokens": "Token",
  "chat.attachments": "Ekler", "chat.system": "Sistem",
  "empty.title": "Bugün ne yapalım?", "empty.subtitle": "Bir model, ajan ya da ekip seç; ücretsiz modeller otomatik yönlendirilir.",
  "empty.chip.explain": "Bu klasörü açıkla", "empty.chip.explainText": "Bu klasörü açıkla: yapısı, ana modülleri ve nasıl çalıştırılacağı.",
  "empty.chip.compare": "@claude @gpt @gemini karşılaştır…", "empty.chip.compareText": "@claude @gpt @gemini şu soruyu yanıtlayın ve cevapları karşılaştırın: ",
  "empty.chip.plan": "/deep-planning", "empty.chip.planText": "/deep-planning ",
  "empty.chip.review": "Son değişiklikleri incele", "empty.chip.reviewText": "Son değişiklikleri incele ve olası hataları listele.",
  // composer
  "composer.placeholder": "Bir şey sor, @ ile model/ajan/dosya, / ile komut ekle…", "composer.placeholderCompare": "Tüm modellere aynı anda sor…",
  "composer.send": "Gönder", "composer.stop": "Durdur", "composer.attach": "Dosya ekle", "composer.folder": "Çalışma klasörü", "composer.noFolder": "Klasör seçilmedi",
  "composer.autoApprove": "Otomatik onay", "composer.hint": "Enter gönderir · Shift+Enter yeni satır · @ · /", "composer.hintCtrl": "Ctrl/Cmd+Enter gönderir · @ · /",
  "mention.models": "Modeller", "mention.agents": "Ajanlar", "mention.files": "Dosyalar", "mention.commands": "Komutlar", "mention.none": "Eşleşme yok",
  "picker.search": "Model ara…", "picker.auto": "Otomatik", "picker.autoFree": "Otomatik (ücretsiz)", "picker.presets": "Ön ayarlar", "picker.special": "Yönlendirme",
  "picker.noModels": "Model bulunamadı. Modeller sayfasından sağlayıcı ekle.", "picker.title": "Model seç", "picker.autoDesc": "Yönlendirici en uygun modeli seçer",
  "picker.autoFreeDesc": "Yalnızca ücretsiz modeller",
  "approve.readProject": "Proje dosyalarını oku", "approve.readAll": "Tüm dosyaları oku", "approve.editProject": "Proje dosyalarını düzenle", "approve.editAll": "Tüm dosyaları düzenle",
  "approve.executeSafe": "Güvenli komutlar", "approve.executeAll": "Tüm komutlar", "approve.browser": "Tarayıcı", "approve.network": "Ağ istekleri", "approve.mcp": "MCP araçları",
  "approve.notify": "Bildirim gönder", "approve.yolo": "YOLO (her şeyi onayla)", "approve.yoloWarn": "YOLO modu tüm izin istemlerini atlar: dosyalar silinebilir, komutlar çalışabilir. Emin misin?",
  // permission
  "perm.title": "İzin gerekiyor", "perm.allow": "İzin ver", "perm.allowSession": "Oturum boyunca izin ver", "perm.deny": "Reddet", "perm.reason": "Reddetme nedeni (isteğe bağlı)",
  "perm.denyReason": "Nedenle reddet", "perm.risk.read_only": "Salt okuma", "perm.risk.read_external": "Dış okuma", "perm.risk.write": "Yazma", "perm.risk.write_external": "Dış yazma",
  "perm.risk.execute_safe": "Güvenli komut", "perm.risk.execute": "Komut", "perm.risk.browser": "Tarayıcı", "perm.risk.network": "Ağ", "perm.risk.mcp": "MCP", "perm.risk.dangerous": "Tehlikeli",
  "perm.more": "{n} bekleyen istek daha",
  // right panel
  "panel.files": "Değişen dosyalar", "panel.todos": "Yapılacaklar", "panel.agents": "Alt ajanlar", "panel.tools": "Araç günlüğü", "panel.noChanges": "Henüz değişiklik yok",
  "panel.noTodos": "Yapılacak yok", "panel.noAgents": "Alt ajan yok", "panel.noTools": "Henüz araç çağrısı yok", "panel.pickCheckpoint": "Kontrol noktası", "panel.latest": "Son",
  "panel.added": "eklendi", "panel.modified": "değişti", "panel.deleted": "silindi", "panel.loadingDiff": "Fark yükleniyor…",
  // compare
  "compare.title": "Karşılaştırma", "compare.addModel": "Model ekle", "compare.empty": "Bir soru sor; her model kendi sütununda yanıtlasın.", "compare.new": "Yeni karşılaştırma",
  "compare.minModels": "En az bir model gerekli",
  // team
  "team.title": "Ekip çalıştır", "team.task": "Görev", "team.taskPlaceholder": "Ekibin çözmesini istediğin görevi yaz…", "team.members": "Üyeler", "team.mode": "Mod",
  "team.mode.parallel": "Paralel", "team.mode.council": "Konsey", "team.mode.pipeline": "Boru hattı", "team.mode.coordinator": "Koordinatör",
  "team.mode.parallelDesc": "Herkes aynı görevi aynı anda yapar", "team.mode.councilDesc": "Modeller yanıtlar, biri sentezler", "team.mode.pipelineDesc": "Çıktı sıradaki üyeye geçer",
  "team.mode.coordinatorDesc": "Bir koordinatör işi üyelere dağıtır", "team.synth": "Sentezleyen / koordinatör", "team.start": "Ekibi başlat", "team.agents": "Ajan profilleri",
  "team.models": "Modeller", "team.minMembers": "En az 2 üye seç", "team.progress": "Ekip ilerlemesi", "team.defaultSynth": "Varsayılan model",
  // palette
  "palette.placeholder": "Komut, sohbet ya da model ara…", "palette.actions": "Eylemler", "palette.sessions": "Sohbetler", "palette.views": "Sayfalar", "palette.models": "Model değiştir",
  "palette.newChat": "Yeni sohbet", "palette.toggleMode": "Plan/Eylem modunu değiştir", "palette.openFolder": "Klasör aç…", "palette.toggleTheme": "Temayı değiştir",
  "palette.toggleSidebar": "Kenar çubuğunu aç/kapat", "palette.toggleRight": "Yan paneli aç/kapat", "palette.runTeam": "Ekip çalıştır…", "palette.newCompare": "Yeni karşılaştırma",
  "palette.language": "Dili değiştir (TR/EN)", "palette.empty": "Sonuç yok",
  // settings (shared)
  "settings.title": "Ayarlar", "settings.language": "Dil", "settings.theme": "Tema", "settings.theme.dark": "Koyu", "settings.theme.light": "Açık", "settings.theme.system": "Sistem",
  "settings.sendWithEnter": "Enter ile gönder", "settings.general": "Genel", "settings.appearance": "Görünüm", "settings.about": "Hakkında",
  // misc
  "toast.folderAdded": "Klasör eklendi", "toast.sessionDeleted": "Sohbet silindi", "toast.folderPrompt": "Klasör yolu:", "toast.error": "Bir hata oluştu",
  "time.justNow": "şimdi", "time.m": "{n} dk", "time.h": "{n} sa", "time.d": "{n} g",
};

const en: Dict = {
  "common.save": "Save", "common.cancel": "Cancel", "common.close": "Close", "common.delete": "Delete", "common.edit": "Edit",
  "common.add": "Add", "common.remove": "Remove", "common.search": "Search", "common.loading": "Loading…", "common.copy": "Copy",
  "common.copied": "Copied", "common.confirm": "Confirm", "common.back": "Back", "common.next": "Next", "common.refresh": "Refresh",
  "common.enable": "Enable", "common.disable": "Disable", "common.enabled": "Enabled", "common.disabled": "Off", "common.free": "Free",
  "common.local": "Local", "common.none": "None", "common.all": "All", "common.yes": "Yes", "common.no": "No", "common.open": "Open",
  "common.retry": "Retry", "common.test": "Test", "common.install": "Install", "common.import": "Import", "common.export": "Export",
  "common.name": "Name", "common.description": "Description", "common.status": "Status", "common.error": "Error", "common.running": "Running",
  "common.stopped": "Stopped", "common.apply": "Apply", "common.reset": "Reset", "common.more": "More", "common.empty": "Empty",
  "common.today": "Today", "common.yesterday": "Yesterday", "common.now": "now", "common.docs": "Docs", "common.getKey": "Get key",
  "common.requests": "requests", "common.tokens": "tokens", "common.model": "Model", "common.provider": "Provider", "common.default": "Default",
  "nav.chat": "Chat", "nav.models": "Models", "nav.mcp": "MCP", "nav.media": "Media Studio", "nav.analytics": "Analytics",
  "nav.automations": "Automations", "nav.settings": "Settings",
  "sidebar.newChat": "New chat", "sidebar.search": "Search messages…", "sidebar.openFolder": "Open folder…", "sidebar.projects": "Projects",
  "sidebar.noProject": "Chats without folder", "sidebar.pinned": "Pinned", "sidebar.noResults": "No results", "sidebar.showArchived": "Show archived",
  "sidebar.hideArchived": "Hide archived", "sidebar.empty": "No chats yet", "sidebar.collapse": "Collapse sidebar", "sidebar.expand": "Expand sidebar",
  "session.rename": "Rename", "session.pin": "Pin", "session.unpin": "Unpin", "session.archive": "Archive",
  "session.unarchive": "Unarchive", "session.delete": "Delete", "session.deleteTitle": "Delete this chat?",
  "session.deleteBody": "“{title}” and all of its sub-chats will be permanently deleted.", "session.untitled": "New chat",
  "session.kind.chat": "Chat", "session.kind.sub_chat": "Sub-chat", "session.kind.sub_agent": "Sub-agent", "session.kind.compare": "Compare",
  "session.kind.team": "Team", "session.openProject": "Change folder", "session.removeProject": "Remove project from list",
  "chat.fork": "Fork", "chat.compare": "Compare models", "chat.team": "Run a team", "chat.rightPanel": "Toggle side panel",
  "chat.mode.plan": "Plan", "chat.mode.act": "Act", "chat.mode.planHint": "Plan mode: read-only, makes a plan (Shift+Tab)",
  "chat.mode.actHint": "Act mode: edits files and runs commands (Shift+Tab)", "chat.jumpLatest": "Jump to latest",
  "chat.showEarlier": "Show {n} earlier messages", "chat.regenerate": "Regenerate", "chat.edit": "Edit & resend",
  "chat.resend": "Send", "chat.thinking": "Thinking", "chat.thought": "Thought", "chat.copyMessage": "Copy message",
  "chat.forkHere": "Fork from here", "chat.subAgent": "Sub-agent", "chat.openChild": "Open sub-chat", "chat.fallback": "Model changed: {from} → {to}",
  "chat.checkpoint": "Checkpoint", "chat.filesChanged": "{n} files changed", "chat.compareChanges": "Compare", "chat.restore": "Restore",
  "chat.restore.files": "Files only", "chat.restore.task": "Task only (chat)", "chat.restore.both": "Files and task",
  "chat.restored": "Checkpoint restored", "chat.runError": "Run failed", "chat.cancelled": "Run stopped",
  "chat.input": "Input", "chat.output": "Output", "chat.noOutput": "(no output)", "chat.running": "running", "chat.cost": "Cost", "chat.tokens": "Tokens",
  "chat.attachments": "Attachments", "chat.system": "System",
  "empty.title": "What shall we build today?", "empty.subtitle": "Pick a model, agent or team; free models are routed automatically.",
  "empty.chip.explain": "Explain this folder", "empty.chip.explainText": "Explain this folder: its structure, main modules and how to run it.",
  "empty.chip.compare": "@claude @gpt @gemini compare…", "empty.chip.compareText": "@claude @gpt @gemini answer this question and compare the answers: ",
  "empty.chip.plan": "/deep-planning", "empty.chip.planText": "/deep-planning ",
  "empty.chip.review": "Review recent changes", "empty.chip.reviewText": "Review the recent changes and list possible bugs.",
  "composer.placeholder": "Ask anything, @ for model/agent/file, / for commands…", "composer.placeholderCompare": "Ask all models at once…",
  "composer.send": "Send", "composer.stop": "Stop", "composer.attach": "Attach file", "composer.folder": "Working folder", "composer.noFolder": "No folder selected",
  "composer.autoApprove": "Auto-approve", "composer.hint": "Enter to send · Shift+Enter newline · @ · /", "composer.hintCtrl": "Ctrl/Cmd+Enter to send · @ · /",
  "mention.models": "Models", "mention.agents": "Agents", "mention.files": "Files", "mention.commands": "Commands", "mention.none": "No match",
  "picker.search": "Search models…", "picker.auto": "Auto", "picker.autoFree": "Auto (free)", "picker.presets": "Presets", "picker.special": "Routing",
  "picker.noModels": "No models found. Add a provider on the Models page.", "picker.title": "Choose model", "picker.autoDesc": "The router picks the best model",
  "picker.autoFreeDesc": "Free models only",
  "approve.readProject": "Read project files", "approve.readAll": "Read all files", "approve.editProject": "Edit project files", "approve.editAll": "Edit all files",
  "approve.executeSafe": "Safe commands", "approve.executeAll": "All commands", "approve.browser": "Browser", "approve.network": "Network requests", "approve.mcp": "MCP tools",
  "approve.notify": "Send notification", "approve.yolo": "YOLO (approve everything)", "approve.yoloWarn": "YOLO skips every permission prompt: files may be deleted and commands will run. Are you sure?",
  "perm.title": "Permission required", "perm.allow": "Allow", "perm.allowSession": "Allow for session", "perm.deny": "Deny", "perm.reason": "Reason for denying (optional)",
  "perm.denyReason": "Deny with reason", "perm.risk.read_only": "Read-only", "perm.risk.read_external": "External read", "perm.risk.write": "Write", "perm.risk.write_external": "External write",
  "perm.risk.execute_safe": "Safe command", "perm.risk.execute": "Command", "perm.risk.browser": "Browser", "perm.risk.network": "Network", "perm.risk.mcp": "MCP", "perm.risk.dangerous": "Dangerous",
  "perm.more": "{n} more pending",
  "panel.files": "Files changed", "panel.todos": "Todos", "panel.agents": "Sub-agents", "panel.tools": "Tool log", "panel.noChanges": "No changes yet",
  "panel.noTodos": "No todos", "panel.noAgents": "No sub-agents", "panel.noTools": "No tool calls yet", "panel.pickCheckpoint": "Checkpoint", "panel.latest": "Latest",
  "panel.added": "added", "panel.modified": "modified", "panel.deleted": "deleted", "panel.loadingDiff": "Loading diff…",
  "compare.title": "Compare", "compare.addModel": "Add model", "compare.empty": "Ask a question; every model answers in its own column.", "compare.new": "New comparison",
  "compare.minModels": "At least one model is required",
  "team.title": "Run a team", "team.task": "Task", "team.taskPlaceholder": "Describe the task for the team…", "team.members": "Members", "team.mode": "Mode",
  "team.mode.parallel": "Parallel", "team.mode.council": "Council", "team.mode.pipeline": "Pipeline", "team.mode.coordinator": "Coordinator",
  "team.mode.parallelDesc": "Everyone works on the same task at once", "team.mode.councilDesc": "Models answer, one synthesizes", "team.mode.pipelineDesc": "Output flows to the next member",
  "team.mode.coordinatorDesc": "A coordinator delegates to members", "team.synth": "Synthesizer / coordinator", "team.start": "Start team", "team.agents": "Agent profiles",
  "team.models": "Models", "team.minMembers": "Pick at least 2 members", "team.progress": "Team progress", "team.defaultSynth": "Default model",
  "palette.placeholder": "Search commands, chats or models…", "palette.actions": "Actions", "palette.sessions": "Chats", "palette.views": "Pages", "palette.models": "Switch model",
  "palette.newChat": "New chat", "palette.toggleMode": "Toggle Plan/Act mode", "palette.openFolder": "Open folder…", "palette.toggleTheme": "Toggle theme",
  "palette.toggleSidebar": "Toggle sidebar", "palette.toggleRight": "Toggle side panel", "palette.runTeam": "Run a team…", "palette.newCompare": "New comparison",
  "palette.language": "Switch language (TR/EN)", "palette.empty": "No results",
  "settings.title": "Settings", "settings.language": "Language", "settings.theme": "Theme", "settings.theme.dark": "Dark", "settings.theme.light": "Light", "settings.theme.system": "System",
  "settings.sendWithEnter": "Send with Enter", "settings.general": "General", "settings.appearance": "Appearance", "settings.about": "About",
  "toast.folderAdded": "Folder added", "toast.sessionDeleted": "Chat deleted", "toast.folderPrompt": "Folder path:", "toast.error": "Something went wrong",
  "time.justNow": "now", "time.m": "{n}m", "time.h": "{n}h", "time.d": "{n}d",
};

const dicts: Record<Lang, Dict> = { tr, en };

export function t(key: string, vars?: Record<string, string | number>): string {
  const lang = useLang.getState().lang;
  let s = dicts[lang][key] ?? dicts.en[key] ?? key;
  if (vars) for (const k of Object.keys(vars)) s = s.split(`{${k}}`).join(String(vars[k]));
  return s;
}

/** Hook version: re-renders on language change. Returns the `t` function. */
export function useT(): typeof t {
  useLang((s) => s.lang);
  return t;
}
