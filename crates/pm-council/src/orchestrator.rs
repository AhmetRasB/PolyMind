//! `orchestrator.py`: the 5-stage sequential council deliberation.

use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::agents::AgentResponse;
use crate::events::{CouncilEvent, CouncilEvents};
use crate::i18n::{t, Lang};
use crate::member::{CouncilEnv, Roster};
use crate::roles::{role_info, RoleConfig};
use crate::summary::CouncilSummary;

/// One round of a session (`{"user_prompt": ..., "responses": [...]}` in Python).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CouncilTurn {
    pub user_prompt: String,
    pub responses: Vec<AgentResponse>,
}

pub struct Council {
    pub env: Arc<CouncilEnv>,
    pub roster: Roster,
}

/// The "previous rounds" block (`context_str`).
pub fn previous_rounds_context(previous_turns: &[CouncilTurn], lang: Lang) -> String {
    if previous_turns.is_empty() {
        return String::new();
    }
    let mut s = t(lang, "\n=== PREVIOUS ROUNDS & COUNCIL CONSENSUS ===\n", "\n=== ÖNCEKİ TURLAR VE VARILAN MUTABAKATLAR ===\n");
    for (i, turn) in previous_turns.iter().enumerate() {
        let idx = i + 1;
        s.push_str(&t(lang, format!("[Round {idx}] User Prompt: {}\n", turn.user_prompt), format!("[Tur {idx}] Kullanıcı Komutu: {}\n", turn.user_prompt)));
        for r in &turn.responses {
            if r.usable() {
                let brief = r.content.lines().rfind(|l| !l.trim().is_empty()).map(|l| l.to_string()).unwrap_or_else(|| t(lang, "Completed", "Tamamlandı"));
                s.push_str(&format!("  • {}: {}\n", r.name, brief));
            }
        }
    }
    s.push_str("===============================================\n\n");
    s
}

struct P<'a> {
    name: &'a str,
    path: &'a str,
    ctx: &'a str,
    task: &'a str,
}

impl Council {
    pub fn new(env: Arc<CouncilEnv>) -> Self {
        Self { roster: Roster::new(env.clone()), env }
    }

    /// Execute a multi-agent council deliberation based on the configured roles.
    /// Returns the responses of the stages that ran (inactive / cancelled stages are absent).
    #[allow(clippy::too_many_arguments)]
    pub async fn discuss(
        &self,
        project_name: &str,
        project_path: &str,
        user_prompt: &str,
        cfg: &RoleConfig,
        previous_turns: &[CouncilTurn],
        lang: Lang,
        events: &CouncilEvents,
        cancel: &CancellationToken,
    ) -> Vec<AgentResponse> {
        let mut responses: Vec<AgentResponse> = Vec::new();
        let context_str = previous_rounds_context(previous_turns, lang);
        let p = P { name: project_name, path: project_path, ctx: &context_str, task: user_prompt };
        events.emit_in(lang, |l| CouncilEvent::Started {
            mode: "discuss".into(),
            project_name: project_name.into(),
            project_path: project_path.into(),
            message: t(
                l,
                format!("🚀 Council Convening: Starting analysis and coding plan for {project_name}..."),
                format!("🚀 Takım Toplanıyor: {project_name} için analiz ve kodlama başlıyor..."),
            ),
        });

        let mut analyst_section = String::new();
        let mut coder_section = String::new();
        let mut reviewer_section = String::new();
        let mut security_section = String::new();
        let mut analyst_name = String::new();
        let mut coder_name = String::new();

        // (role key, default member id)
        let defaults = [("analyst", "claude"), ("coder", "codex"), ("reviewer", "cursor"), ("security", "grok"), ("tester", "agy")];
        let mut cancelled = false;

        for (i, (role, default_id)) in defaults.iter().enumerate() {
            if !cfg.is_active(role) {
                continue;
            }
            if cancel.is_cancelled() {
                cancelled = true;
                break;
            }
            let stage = (i + 1) as u8;
            let member = self.roster.get_or(cfg.member_for(role).unwrap_or(default_id), default_id);
            let name = member.name();
            let prompt = match *role {
                "analyst" => analyst_prompt(lang, &p, &name, cfg),
                "coder" => coder_prompt(lang, &p, &name, &analyst_section, &analyst_name),
                "reviewer" => reviewer_prompt(lang, &p, &name, &analyst_section, &coder_section, &coder_name),
                "security" => security_prompt(lang, &p, &name, &analyst_section, &coder_section, &reviewer_section),
                _ => tester_prompt(lang, &p, &name, &analyst_section, &coder_section, &reviewer_section, &security_section),
            };
            events.emit_in(lang, |l| {
                let info = role_info(role, l);
                CouncilEvent::StageStarted {
                    stage,
                    total: 5,
                    role: role.to_string(),
                    role_title: info.title,
                    agent_id: member.id(),
                    agent_name: name.clone(),
                    icon: info.icon,
                    message: stage_status(l, stage, &name),
                }
            });
            let mut resp = member.execute(&self.env, &prompt, Path::new(project_path), false, lang, role, cancel).await;
            if resp.success && resp.content.trim().is_empty() {
                resp.success = false;
            }
            if cancel.is_cancelled() && !resp.usable() {
                resp.cancelled = true;
            }
            events.emit(CouncilEvent::StageFinished {
                stage,
                role: role.to_string(),
                status: resp.status().to_string(),
                error: if resp.usable() { None } else { resp.error.clone() },
                response: resp.clone(),
            });
            let section = section_for(role, &name, &resp);
            match *role {
                "analyst" => {
                    analyst_section = section;
                    analyst_name = name.clone();
                }
                "coder" => {
                    coder_section = section;
                    coder_name = name.clone();
                }
                "reviewer" => reviewer_section = section,
                "security" => security_section = section,
                _ => {}
            }
            let stop = resp.cancelled;
            responses.push(resp);
            if stop {
                cancelled = true;
                break;
            }
        }

        let summary = |l: Lang| CouncilSummary::from_responses_min(&responses, l, self.env.min_stages);
        let ready = summary(lang).ready;
        events.emit_in(lang, |l| CouncilEvent::Summary { summary: summary(l) });
        events.emit_in(lang, |l| CouncilEvent::Finished {
            mode: "discuss".into(),
            success: ready && !cancelled,
            status: if cancelled { "cancelled" } else if ready { "completed" } else { "failed" }.into(),
            message: if cancelled {
                t(l, "Interrupted.", "İşlem durduruldu.")
            } else if ready {
                t(l, "Council deliberation finished.", "Konsey görüşmesi tamamlandı.")
            } else {
                summary(l).message
            },
        });
        responses
    }
}

fn stage_status(lang: Lang, stage: u8, name: &str) -> String {
    match stage {
        1 => t(lang, format!("🟣 [1/5] {name} (Architect) is analyzing the codebase and drafting the roadmap..."), format!("🟣 [1/5] {name} (Mimar) analizi ve mimari planı hazırlıyor...")),
        2 => t(lang, format!("🟢 [2/5] {name} (Coder) is inspecting the code and crafting concrete implementations..."), format!("🟢 [2/5] {name} (Coder) kodları inceliyor ve somut çözümü yazıyor...")),
        3 => t(lang, format!("🔵 [3/5] {name} (Reviewer) is performing code review and optimization analysis..."), format!("🔵 [3/5] {name} (Reviewer) kod incelemesini ve optimizasyon önerilerini hazırlıyor...")),
        4 => t(lang, format!("🔴 [4/5] {name} (Security) is auditing security vulnerabilities and edge cases..."), format!("🔴 [4/5] {name} (Güvenlik) uç durum ve güvenlik denetimini gerçekleştiriyor...")),
        _ => t(lang, format!("🟡 [5/5] {name} (QA & Synthesis Lead) is finalizing the test strategy and consensus plan..."), format!("🟡 [5/5] {name} (Test Lideri) test ve nihai konsensüs raporunu tamamlıyor...")),
    }
}

/// The `*_section` context blocks (English in both languages, as in the original).
fn section_for(role: &str, name: &str, r: &AgentResponse) -> String {
    let ok = r.success && !r.content.is_empty();
    match role {
        "analyst" => {
            if ok {
                format!("=== ARCHITECTURAL ANALYSIS ({name}) ===\n{}\n", r.content)
            } else if r.is_limited {
                format!("=== ARCHITECT ({name}) STATUS ===\n({name} rate/session limit active. Council continues with remaining members.)\n")
            } else {
                format!("=== ARCHITECT ({name}) STATUS ===\n({name} did not deliver an answer, so there is nothing to build on from this stage.)\n")
            }
        }
        "coder" => {
            if ok {
                format!("=== CODING IMPLEMENTATION ({name}) ===\n{}\n", r.content)
            } else {
                format!("=== CODER ({name}) STATUS ===\n({name} did not deliver an answer, so there is nothing to build on from this stage.)\n")
            }
        }
        "reviewer" => {
            if ok {
                format!("=== CODE REVIEW & OPTIMIZATION ({name}) ===\n{}\n", r.content)
            } else if r.is_limited {
                format!("=== REVIEWER ({name}) STATUS ===\n({name} awaiting auth/limit. Council continues.)\n")
            } else {
                format!("=== REVIEWER ({name}) STATUS ===\n({name} did not deliver an answer, so there is nothing to build on from this stage.)\n")
            }
        }
        "security" => {
            if ok {
                format!("=== SECURITY & EDGE-CASE AUDIT ({name}) ===\n{}\n", r.content)
            } else {
                format!("=== SECURITY ({name}) STATUS ===\n({name} did not deliver an answer, so there is nothing to build on from this stage.)\n")
            }
        }
        _ => String::new(),
    }
}

fn analyst_prompt(lang: Lang, p: &P, name: &str, cfg: &RoleConfig) -> String {
    let (n, path, ctx, task) = (p.name, p.path, p.ctx, p.task);
    match lang {
        Lang::En => format!(
            "You are the Architect & System Analyst ({name}) on this project.\n\
             Project Name: {n}\n\
             Project Directory: {path}\n\
             {ctx}\n\
             The user gave the following task / instruction:\n\
             \"{task}\"\n\n\
             Please inspect the existing project files and structure to:\n\
             1. Perform a requirement analysis and assess the current state.\n\
             2. Identify key files and modules to modify, create, or inspect.\n\
             3. Provide a clear architectural roadmap for your council teammates: \
             Coder ({}), Reviewer ({}), Security ({}), and Tester ({}).",
            cfg.coder, cfg.reviewer, cfg.security, cfg.tester
        ),
        Lang::Tr => format!(
            "Sen bu projedeki Mimarsın (Architect & Analyst - {name}).\n\
             Proje Adı: {n}\n\
             Proje Dizini: {path}\n\
             {ctx}\n\
             Kullanıcı şu komutu / görevi verdi:\n\
             \"{task}\"\n\n\
             Lütfen projenin mevcut dosyalarını ve durumunu inceleyerek:\n\
             1. İhtiyaç analizi ve mevcut durum tespitini yap.\n\
             2. Değiştirilmesi, eklenmesi veya incelenmesi gereken ana dosya ve modülleri belirle.\n\
             3. Ekip arkadaşların Coder ({}), Reviewer ({}), Security ({}) ve Tester ({}) için mimari bir yol haritası sun.",
            cfg.coder, cfg.reviewer, cfg.security, cfg.tester
        ),
    }
}

fn coder_prompt(lang: Lang, p: &P, name: &str, analyst_section: &str, analyst_name: &str) -> String {
    let (n, path, ctx, task) = (p.name, p.path, p.ctx, p.task);
    match lang {
        Lang::En => format!(
            "You are the Lead Developer & Coding Specialist ({name}) on this project.\n\
             Project Name: {n}\n\
             Project Directory: {path}\n\
             {ctx}\n\
             User Task:\n\
             \"{task}\"\n\n\
             {analyst_section}\n\
             Please inspect the relevant project files and codebase to:\n\
             1. Evaluate the Architect's ({analyst_name}) analysis (points you agree with or refine).\n\
             2. Write concrete code blocks, function/class implementations, and exact changes needed.\n\
             3. Note any important technical details or package dependencies."
        ),
        Lang::Tr => format!(
            "Sen bu projedeki Baş Geliştiricisin (Senior Developer & Coder - {name}).\n\
             Proje Adı: {n}\n\
             Proje Dizini: {path}\n\
             {ctx}\n\
             Kullanıcının görevi:\n\
             \"{task}\"\n\n\
             {analyst_section}\n\
             Lütfen projedeki ilgili dosyaları ve kodu inceleyerek:\n\
             1. Mimarın ({analyst_name}) analizini değerlendir (katıldığın ve geliştirmek istediğin noktalar).\n\
             2. Gereken somut kod bloklarını, fonksiyon veya sınıf implementasyonlarını eksiksiz açıkla ve yaz.\n\
             3. Varsa dikkat edilmesi gereken teknik detayları ve paket bağımlılıklarını belirt."
        ),
    }
}

fn reviewer_prompt(lang: Lang, p: &P, name: &str, analyst_section: &str, coder_section: &str, coder_name: &str) -> String {
    let (n, path, ctx, task) = (p.name, p.path, p.ctx, p.task);
    match lang {
        Lang::En => format!(
            "You are the Senior Code Reviewer & Optimization Specialist ({name}) on this project.\n\
             Project Name: {n}\n\
             Project Directory: {path}\n\
             {ctx}\n\
             User Task:\n\
             \"{task}\"\n\n\
             {analyst_section}\n\
             {coder_section}\n\
             Please inspect the project files and the Coder's ({coder_name}) proposed solution to:\n\
             1. Review code quality, performance, clean code practices, and refactoring opportunities.\n\
             2. Point out any missed functional details or practical improvements."
        ),
        Lang::Tr => format!(
            "Sen bu projedeki Kıdemli Kod İnceleyici ve Optimizasyon Uzmanısın (Reviewer - {name}).\n\
             Proje Adı: {n}\n\
             Proje Dizini: {path}\n\
             {ctx}\n\
             Kullanıcının görevi:\n\
             \"{task}\"\n\n\
             {analyst_section}\n\
             {coder_section}\n\
             Lütfen projedeki kodları ve Coder'ın ({coder_name}) sunduğu çözümü inceleyerek:\n\
             1. Kod önerilerini gözden geçir; performans, temiz kod (clean code) ve refactoring önerilerini belirt.\n\
             2. Varsa gözden kaçan fonksiyonel detayları veya pratik iyileştirmeleri sun."
        ),
    }
}

fn security_prompt(lang: Lang, p: &P, name: &str, analyst_section: &str, coder_section: &str, reviewer_section: &str) -> String {
    let (n, path, ctx, task) = (p.name, p.path, p.ctx, p.task);
    match lang {
        Lang::En => format!(
            "You are the Security, Fault-Tolerance & Edge-Case Analyst ({name}) on this project.\n\
             Project Name: {n}\n\
             Project Directory: {path}\n\
             {ctx}\n\
             User Task:\n\
             \"{task}\"\n\n\
             {analyst_section}\n\
             {coder_section}\n\
             {reviewer_section}\n\
             Please inspect the project and your teammates' architectural/coding proposals to:\n\
             1. Audit for security vulnerabilities, authorization flaws, and data leakage risks.\n\
             2. Analyze critical edge cases, exception handling, network/timeout failures, and unexpected inputs.\n\
             3. Specify concrete defensive mechanisms to harden fragile points in the code."
        ),
        Lang::Tr => format!(
            "Sen bu projedeki Güvenlik, Hata Toleransı ve Uç Durum Analistisin ({name}).\n\
             Proje Adı: {n}\n\
             Proje Dizini: {path}\n\
             {ctx}\n\
             Kullanıcının görevi:\n\
             \"{task}\"\n\n\
             {analyst_section}\n\
             {coder_section}\n\
             {reviewer_section}\n\
             Lütfen projeyi ve ekip arkadaşlarının sunduğu mimari/kodlama çözümlerini inceleyerek:\n\
             1. Güvenlik açıkları, yetkilendirme sorunları ve veri sızıntısı risklerini denetle.\n\
             2. Kritik uç durumları (edge cases), exception handling, ağ/timeout ve beklenmedik girdileri analiz et.\n\
             3. Kodun kırılgan noktalarını güçlendirecek net savunma mekanizmalarını belirt."
        ),
    }
}

fn tester_prompt(lang: Lang, p: &P, name: &str, analyst_section: &str, coder_section: &str, reviewer_section: &str, security_section: &str) -> String {
    let (n, path, ctx, task) = (p.name, p.path, p.ctx, p.task);
    match lang {
        Lang::En => format!(
            "You are the Principal Engineer, QA & Synthesis Lead ({name}) on this project.\n\
             Project Name: {n}\n\
             Project Directory: {path}\n\
             {ctx}\n\
             User Task:\n\
             \"{task}\"\n\n\
             {analyst_section}\n\
             {coder_section}\n\
             {reviewer_section}\n\
             {security_section}\n\
             Please evaluate all council members' proposals and the project codebase to:\n\
             1. Define test scenarios, unit/integration tests, and verification criteria.\n\
             2. Establish council consensus (resolve any trade-offs or conflicts).\n\
             3. Present a clear, bulleted final consensus summary and step-by-step execution plan."
        ),
        Lang::Tr => format!(
            "Sen bu projedeki Baş Mühendis ve Test Liderisin ({name}).\n\
             Proje Adı: {n}\n\
             Proje Dizini: {path}\n\
             {ctx}\n\
             Kullanıcının görevi:\n\
             \"{task}\"\n\n\
             {analyst_section}\n\
             {coder_section}\n\
             {reviewer_section}\n\
             {security_section}\n\
             Lütfen tüm ekip arkadaşlarının sunduğu yaklaşımları ve projenin kod tabanını değerlendirerek:\n\
             1. Test senaryolarını, birim/entegrasyon testlerini ve performans gereksinimlerini belirle.\n\
             2. Ekip arasındaki mutabakatı sağla (varsa çelişkileri çöz).\n\
             3. Kullanıcı için net, maddeler halinde nihai bir konsensüs özeti ve uygulanacak adım adım eylem planı sun."
        ),
    }
}

