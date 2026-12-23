// POLYMIND: Worktrees strings (EN + TR).
import { makeTranslator, type Entry } from "../common/translate.ts";

const S = {
  title: ["Worktrees", "Çalışma ağaçları"],
  subtitle: [
    "Extra folders of the same git project, each on its own branch, so an agent can work without touching your main folder.",
    "Aynı git projesinin, her biri kendi dalında ekstra klasörleri: bir ajan ana klasörünüze dokunmadan çalışabilir.",
  ],
  unavailable: ["This Polymind version has no worktrees.", "Bu Polymind sürümünde çalışma ağaçları yok."],
  loading: ["Looking at your projects…", "Projeleriniz inceleniyor…"],
  offline: ["Connecting to Polymind… The list loads as soon as the connection is back.", "Polymind'e bağlanılıyor… Bağlantı gelince liste yüklenir."],
  retry: ["Retry", "Yeniden dene"],
  refresh: ["Refresh", "Yenile"],
  close: ["Close", "Kapat"],
  cancel: ["Cancel", "Vazgeç"],
  loadFailed: ["Could not load the worktrees: {e}", "Çalışma ağaçları yüklenemedi: {e}"],
  actionFailed: ["Something went wrong: {e}", "Bir sorun oluştu: {e}"],
  noGit: [
    "git was not found on this computer. Install git to use worktrees.",
    "Bu bilgisayarda git bulunamadı. Çalışma ağaçlarını kullanmak için git kurun.",
  ],
  noProjects: [
    "No project yet. Add a project folder first (Projects), then its worktrees show up here.",
    "Henüz proje yok. Önce bir proje klasörü ekleyin (Projeler); çalışma ağaçları burada görünür.",
  ],
  noGitProjects: [
    "None of your projects is a git repository yet, so there is nothing to show.",
    "Projelerinizin hiçbiri henüz bir git deposu değil, gösterilecek bir şey yok.",
  ],
  newWorktree: ["New worktree", "Yeni çalışma ağacı"],
  // not git
  notGitTitle: ["Folders without git", "Git olmayan klasörler"],
  notGitDesc: ["Worktrees need a git repository. These projects are not one.", "Çalışma ağaçları bir git deposu ister. Bu projeler depo değil."],
  notGitBadge: ["Not a git repository", "Git deposu değil"],
  notGitHint: [
    "Worktrees need git: run \u201cgit init\u201d in this folder and make a first commit.",
    "Çalışma ağaçları için git gerekir: bu klasörde \u201cgit init\u201d çalıştırın ve ilk commit'i yapın.",
  ],
  gitMissingHint: [
    "Git is not installed or not on the PATH, so this folder cannot be read.",
    "Git kurulu değil ya da PATH içinde bulunamadı, bu yüzden klasör okunamıyor.",
  ],
  unavailableBadge: ["Cannot be read", "Okunamıyor"],
  // repo section
  sharedNote: ["Same repository as {name}", "{name} ile aynı depo"],
  prune: ["Clean up missing", "Eksikleri temizle"],
  pruned: ["Removed {n} stale entries.", "{n} eski kayıt temizlendi."],
  prunedNone: ["Nothing to clean up.", "Temizlenecek bir şey yok."],
  // rows
  main: ["Main folder", "Ana klasör"],
  detached: ["detached", "ayrık"],
  noCommitsYet: ["no commits yet", "henüz commit yok"],
  dirtyN: ["{n} changed files", "{n} değişen dosya"],
  dirtyOne: ["1 changed file", "1 değişen dosya"],
  clean: ["No changes", "Değişiklik yok"],
  locked: ["Locked", "Kilitli"],
  missing: ["Folder is gone", "Klasör yok"],
  sessionsN: ["{n} sessions", "{n} oturum"],
  sessionOne: ["1 session", "1 oturum"],
  running: ["running", "çalışıyor"],
  newSession: ["New session here", "Burada yeni oturum"],
  openSession: ["Open", "Aç"],
  copyPath: ["Copy path", "Yolu kopyala"],
  copied: ["Copied", "Kopyalandı"],
  remove: ["Remove", "Kaldır"],
  sessionFailed: ["Could not start a session: {e}", "Oturum başlatılamadı: {e}"],
  // create dialog
  dlgTitle: ["New worktree", "Yeni çalışma ağacı"],
  dlgDesc: ["Creates a new folder next to your project, on its own branch.", "Projenizin yanında, kendi dalında yeni bir klasör oluşturur."],
  dlgProject: ["Project", "Proje"],
  dlgKindNew: ["New branch", "Yeni dal"],
  dlgKindExisting: ["Existing branch", "Var olan dal"],
  dlgBranchName: ["New branch name", "Yeni dalın adı"],
  dlgBase: ["Start from", "Başlangıç noktası"],
  dlgExisting: ["Branch to open", "Açılacak dal"],
  dlgInUse: ["(already open in another folder)", "(başka bir klasörde zaten açık)"],
  dlgFolder: ["Folder name", "Klasör adı"],
  dlgWhere: ["Will be created at", "Oluşturulacak yer"],
  dlgCreate: ["Create worktree", "Çalışma ağacını oluştur"],
  dlgCreating: ["Creating…", "Oluşturuluyor…"],
  dlgPick: ["Choose…", "Seçin…"],
  dlgBranchesLoading: ["Reading branches…", "Dallar okunuyor…"],
  created: ["Worktree created: {path}", "Çalışma ağacı oluşturuldu: {path}"],
  // remove dialog
  rmTitle: ["Remove this worktree?", "Bu çalışma ağacı kaldırılsın mı?"],
  rmText: [
    "The folder {path} will be deleted from disk. The branch {branch} and its commits stay in the repository.",
    "{path} klasörü diskten silinecek. {branch} dalı ve işlenmiş değişiklikleri depoda kalır.",
  ],
  rmDirty: [
    "It has {n} uncommitted changes. They will be lost for good.",
    "{n} işlenmemiş değişikliği var. Kalıcı olarak kaybolacaklar.",
  ],
  rmDirtyOne: [
    "It has 1 uncommitted change. It will be lost for good.",
    "1 işlenmemiş değişikliği var. Kalıcı olarak kaybolacak.",
  ],
  rmSessions: [
    "{n} sessions work in this folder. They stay in your list but can no longer read or change its files.",
    "{n} oturum bu klasörde çalışıyor. Listenizde kalırlar ama artık dosyalarını okuyamaz veya değiştiremezler.",
  ],
  rmSessionOne: [
    "1 session works in this folder. It stays in your list but can no longer read or change its files.",
    "1 oturum bu klasörde çalışıyor. Listenizde kalır ama artık dosyalarını okuyamaz veya değiştiremez.",
  ],
  rmForce: ["Remove it anyway and discard the changes", "Yine de kaldır ve değişiklikleri at"],
  rmDeleteBranch: ["Also delete the branch {branch} (only if it is fully merged)", "{branch} dalını da sil (yalnızca tamamen birleştirilmişse)"],
  rmConfirm: ["Remove worktree", "Çalışma ağacını kaldır"],
  rmRemoving: ["Removing…", "Kaldırılıyor…"],
  removed: ["Worktree removed.", "Çalışma ağacı kaldırıldı."],
  removedBranchKept: ["Worktree removed. The branch was kept: {e}", "Çalışma ağacı kaldırıldı. Dal korundu: {e}"],
  needForce: [
    "git refused: the folder has uncommitted changes. Tick the box below to remove it anyway.",
    "git reddetti: klasörde işlenmemiş değişiklikler var. Yine de kaldırmak için aşağıdaki kutuyu işaretleyin.",
  ],
  rmTextDetached: [
    "The folder {path} will be deleted from disk. It is not on a branch (detached at {head}); commits that no branch points to can be lost.",
    "{path} klasörü diskten silinecek. Bir dalda değil ({head} üzerinde ayrık); hiçbir dalın göstermediği işlemeler kaybolabilir.",
  ],
  detachedAt: ["Detached at {head}", "{head} üzerinde ayrık"],
  rmLocked: [
    "This worktree is locked{reason}. Removing it anyway unlocks and deletes it.",
    "Bu çalışma ağacı kilitli{reason}. Yine de kaldırmak kilidi açar ve klasörü siler.",
  ],
  rmForceLocked: ["Remove it anyway, even though it is locked", "Kilitli olsa da yine de kaldır"],
  // server and git errors, worded here
  errExistsNotEmpty: ["{path} already exists and is not empty. Pick another folder name.", "{path} zaten var ve boş değil. Başka bir klasör adı seçin."],
  errBranchInUse: [
    "The branch {branch} is already open in {path}. Pick another branch or create a new one.",
    "{branch} dalı zaten {path} içinde açık. Başka bir dal seçin ya da yeni bir dal oluşturun.",
  ],
  errBadBranch: [
    "'{branch}' is not a valid branch name. Leave out spaces and the characters ~ ^ : ? * [ \\, do not use \"..\" or start a part with a dot or '-', and do not name it \"@\" or HEAD.",
    "'{branch}' geçerli bir dal adı değil. Boşluk ve ~ ^ : ? * [ \\ karakterlerini kullanmayın, \"..\" yazmayın, bir bölümü nokta ya da '-' ile başlatmayın, adı \"@\" ya da HEAD olmasın.",
  ],
  errUnknownBranch: ["'{branch}' is not a known branch.", "'{branch}' bilinen bir dal değil."],
  errUnknownBase: ["'{ref}' is not a known commit or branch.", "'{ref}' bilinen bir işleme ya da dal değil."],
  errBadFolder: [
    "The folder name may only use the letters a-z and A-Z (no accented letters), digits, '-', '_' and '.' (max 64), and must not start with a dot.",
    "Klasör adında yalnızca a-z ve A-Z harfleri (ç, ğ, ı, ö, ş, ü gibi harfler olmadan), rakamlar, '-', '_' ve '.' olabilir (en çok 64) ve nokta ile başlayamaz.",
  ],
  errBranchExists: ["A branch named {branch} already exists. Pick another name or use \"Existing branch\".", "{branch} adında bir dal zaten var. Başka bir ad seçin ya da \"Var olan dal\" seçeneğini kullanın."],
  errRunActive: ["A run in \"{title}\" is still working in this worktree. Stop it first.", "\"{title}\" oturumundaki bir çalışma bu klasörde hâlâ sürüyor. Önce onu durdurun."],
  errLocked: [
    "This worktree is locked. Tick the box below to remove it anyway.",
    "Bu çalışma ağacı kilitli. Yine de kaldırmak için aşağıdaki kutuyu işaretleyin.",
  ],
  errNameRequired: ["Enter a folder name.", "Bir klasör adı yazın."],
  errOffline: ["Connecting to Polymind… Try again once the connection is back.", "Polymind'e bağlanılıyor… Bağlantı gelince yeniden deneyin."],
  errFolderGone: ["The project folder does not exist any more. It was moved or deleted.", "Proje klasörü artık yok. Taşınmış ya da silinmiş."],
  errNoCommits: [
    "This repository has no commits yet. Make a first commit, then create a worktree.",
    "Bu depoda henüz commit yok. Önce ilk commit'i yapın, sonra çalışma ağacı oluşturun.",
  ],
  branchNotMerged: [
    "the branch has commits that are not merged anywhere. Delete it in git yourself if you are sure.",
    "dalda hiçbir yere birleştirilmemiş commit'ler var. Eminseniz dalı git ile kendiniz silin.",
  ],
  rmTextMissing: [
    "The folder {path} is already gone. Only git's record of it is removed. The branch {branch} stays in the repository.",
    "{path} klasörü zaten yok. Yalnızca git'teki kaydı silinir. {branch} dalı depoda kalır.",
  ],
  otherTitle: ["Other projects", "Diğer projeler"],
  otherDesc: [
    "Worktrees need a git repository with a folder that can be read. These projects cannot show any.",
    "Çalışma ağaçları, okunabilen bir klasördeki git deposunu ister. Bu projeler gösteremez.",
  ],
  missingBadge: ["Folder is gone", "Klasör yok"],
  newWorktreeDisabled: ["Add a project that is a git repository first.", "Önce git deposu olan bir proje ekleyin."],
  noBranchesFree: [
    "Every branch is already open in a folder. Create a new branch instead.",
    "Her dal zaten bir klasörde açık. Bunun yerine yeni bir dal oluşturun.",
  ],
  errNotWorktree: ["That folder is no longer a worktree of this repository. Refresh the list.", "Bu klasör artık bu deponun bir çalışma ağacı değil. Listeyi yenileyin."],
  errGitFailed: ["git could not do this.", "git bu işlemi yapamadı."],
  errGitTimeout: ["git took too long and was stopped. Try again.", "git çok uzun sürdü ve durduruldu. Yeniden deneyin."],
  errGitMissing: [
    "Git is not installed or not on the PATH.",
    "Git kurulu değil ya da PATH içinde bulunamadı.",
  ],
  errPermission: ["git could not write there: permission denied.", "git oraya yazamadı: izin verilmedi."],
  errGitBusy: [
    "Another git command is running in this repository. Try again in a moment.",
    "Bu depoda başka bir git komutu çalışıyor. Biraz sonra yeniden deneyin.",
  ],
  errUnknownRef: ["git does not know that branch or commit.", "git bu dalı ya da işlemeyi tanımıyor."],
  errExists: ["That folder or branch already exists. Pick another name.", "Bu klasör ya da dal zaten var. Başka bir ad seçin."],
  errCannotCreate: ["Cannot create the folder {path}.", "{path} klasörü oluşturulamıyor."],
  errMainCheckout: [
    "The main folder of a repository cannot be removed here.",
    "Bir deponun ana klasörü buradan kaldırılamaz.",
  ],
  errPickBranch: [
    "Pick either an existing branch to open or a new branch name.",
    "Ya açılacak var olan bir dal seçin ya da yeni bir dal adı yazın.",
  ],
  errBranchInUseOther: [
    "That branch is already open in another folder. Pick another branch or create a new one.",
    "Bu dal zaten başka bir klasörde açık. Başka bir dal seçin ya da yeni bir dal oluşturun.",
  ],
  errBadPath: [
    "That folder cannot be used. Give a full path on an existing disk, without '..' or invisible characters.",
    "Bu klasör kullanılamaz. Var olan bir diskte, '..' ve görünmeyen karakter içermeyen tam bir yol verin.",
  ],
  errNotGit: ["This folder is not a git repository.", "Bu klasör bir git deposu değil."],
} as const satisfies Record<string, Entry>;

export type WtKey = keyof typeof S;
export const tw = makeTranslator<WtKey>(S);
