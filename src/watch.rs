//! Read-only helper output and shortcuts back to the helper's own chat.
use super::*;
use std::io::{Read, Seek, SeekFrom};

pub(super) struct Watch {
    back: View,
    job: Value,
    output: Arc<Mutex<Arc<str>>>,
    _stop: Sender<()>,
}

impl Watch {
    fn new(back: View, job: Value, ctx: egui::Context) -> Self {
        let id = text(&job, "id").to_owned();
        let (stop, wait) = channel();
        let output = Arc::new(Mutex::new(Arc::from("")));
        let shared = output.clone();
        std::thread::spawn(move || {
            const KEEP: u64 = 200_000;
            if !jobs::valid_id(&id) {
                return;
            }
            let path = data_dir().join("jobs").join(format!("{id}.log"));
            let mut tail = Vec::new();
            let mut offset = 0;
            loop {
                if let Ok(mut file) = std::fs::File::open(&path)
                    && let Ok(meta) = file.metadata()
                    && meta.len() > offset
                {
                    let start = offset.max(meta.len().saturating_sub(KEEP));
                    if file.seek(SeekFrom::Start(start)).is_ok() {
                        let old = tail.len();
                        let _ = file.take(KEEP).read_to_end(&mut tail);
                        offset = start + (tail.len() - old) as u64;
                        tail.drain(..tail.len().saturating_sub(KEEP as usize));
                        let words = jobs::clean(&String::from_utf8_lossy(&tail));
                        *shared.lock().unwrap() = words.into();
                        ctx.request_repaint();
                    }
                }
                if !matches!(wait.recv_timeout(Duration::from_millis(700)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)) {
                    break;
                }
            }
        });
        Self { back, job, output, _stop: stop }
    }
}

pub(super) fn model(job: &Value) -> String {
    let mut name = text(job, "model").to_owned();
    if name.is_empty() {
        name = "model not reported".into();
    }
    let effort = text(job, "effort");
    if !effort.is_empty() {
        name.push_str(&format!(", {effort} effort"));
    }
    name
}

pub(super) fn took(job: &Value) -> String {
    let end = job["ended"].as_f64().unwrap_or_else(|| if job["status"] == "running" { now() } else { num(job, "beat") });
    let seconds = (end - num(job, "started")).max(0.);
    if seconds < 60. { format!("{seconds:.0}s") } else { span(seconds) }
}

pub(super) fn row(ui: &mut Ui, job: &Value, helper: &str, account: &str, buttons: impl FnOnce(&mut Ui)) {
    let l = look(ui);
    ui.horizontal(|ui| {
        task_mark(ui, text(job, "status"), accent());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            ui.set_width((ui.available_width() - 184.).max(100.));
            let title = text(job, "title");
            ui.add(egui::Label::new(plain(title, 14., l.ink)).truncate()).on_hover_text(title);
            let mut detail = format!("{helper} ({}), asked by {account}, {}", model(job), took(job));
            if job["status"] == "running" && !text(job, "doing").is_empty() {
                detail.push_str(&format!(", {}", text(job, "doing")));
            }
            ui.label(plain(detail, 12.5, l.soft));
        });
        buttons(ui);
    });
}

fn resume_args(edit: bool, session: &str) -> Option<Vec<String>> {
    if !jobs::uuid(session) {
        return None;
    }
    let mut args = vec!["resume".into()];
    args.extend(helpers::tool("codex")?.open[usize::from(edit)].iter().map(|s| s.to_string()));
    args.push(session.into());
    Some(args)
}

impl App {
    fn resume_job(&mut self, job: &Value, helper: &Helper) -> Res<()> {
        let session = text(job, "session");
        if let Some(tab) = self.resumed.get(session)
            && self.windows.contains_key(tab)
        {
            self.view = View::Helper(helper.id.clone());
            self.details = false;
            self.selected.insert((true, helper.id.clone()), tab.clone());
            self.reveal_tab = Some(tab.clone());
            return Ok(());
        }
        let mut args = resume_args(helper.edit, session).ok_or("Invalid session")?;
        args.insert(0, find_program("codex")?.to_string_lossy().into_owned());
        let mut project = text(job, "project").to_owned();
        if !std::path::Path::new(&project).is_dir() {
            project = self.config.project.clone();
        }
        let tab = self.launch(&args, &project, &helper.id, None, None)?;
        self.resumed.insert(session.into(), tab);
        Ok(())
    }

    pub(super) fn job_buttons(&mut self, ui: &mut Ui, job: &Value) {
        let id = text(job, "id");
        if (job["has_log"] == true || !text(job, "error").is_empty()) && jobs::valid_id(id) && button(ui, "Watch", None) {
            self.watch = Some(Watch::new(self.view.clone(), job.clone(), ui.ctx().clone()));
            self.view = View::Job(id.into());
        }
        if matches!(text(job, "status"), "done" | "failed" | "stopped")
            && jobs::uuid(text(job, "session"))
            && let Some(helper) = self.config.helpers.iter().find(|h| h.id == text(job, "helper") && h.kind == "codex").cloned()
            && button(ui, "Open chat", None)
            && let Err(error) = self.resume_job(job, &helper)
        {
            self.fail(error);
        }
    }

    pub(super) fn job_page(&mut self, ui: &mut Ui, id: &str) {
        let Some(watch) = &mut self.watch else {
            self.view = View::Overview;
            return;
        };
        if let Some(job) = self.snap.jobs.iter().find(|j| text(j, "id") == id) {
            watch.job = job.clone();
        }
        let job = watch.job.clone();
        let output = watch.output.lock().unwrap().clone();
        let l = look(ui);
        if button(ui, "Back", None) {
            self.view = watch.back.clone();
            return;
        }
        ui.label(bold(text(&job, "title"), 20., l.ink));
        ui.horizontal_wrapped(|ui| {
            ui.label(plain(format!("{} ({})", self.name(text(&job, "helper")), model(&job)), 14., l.ink));
            pill(ui, text(&job, "status"), l.ink, l.raised);
            ui.label(plain(took(&job), 13., l.soft));
        });
        ui.add_space(10.);
        card(ui, |ui| {
            ScrollArea::vertical().id_salt(("job", id)).stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                let error = jobs::clean(text(&job, "error"));
                if !output.trim().is_empty() {
                    ui.add(egui::Label::new(plain(&*output, 13., l.ink).monospace()).wrap().selectable(true));
                } else if job["status"] == "running" {
                    ui.label(plain("Nothing printed yet", 14., l.soft));
                    if now() - num(&job, "started") > 15. {
                        ui.label(plain("This helper only shows its answer at the end.", 13., l.soft));
                    }
                } else if error.is_empty() {
                    ui.label(plain("It printed nothing", 14., l.soft));
                }
                // Local helpers also write their final error to the log.
                if !error.is_empty() && matches!(text(&job, "status"), "failed" | "stopped") && !output.contains(&error) {
                    ui.label(plain(error, 14., l.ink));
                }
            });
        });
    }
}

#[test]
fn narrow_job_row() {
    let ctx = egui::Context::default();
    setup(&ctx);
    let job = json!({"title":"W".repeat(120),"model":"example-model","effort":"medium","status":"done","started":1,"ended":241});
    for theme in themes::THEMES {
        use_theme(&ctx, theme.id);
        for mode in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(mode);
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(530.);
                card(ui, |ui| {
                    row(ui, &job, "ChatGPT", "Main", |ui| {
                        for name in ["Watch", "Open chat"] {
                            button(ui, name, None);
                            assert!(ui.min_rect().right() <= ui.max_rect().right() + 1.);
                        }
                    })
                });
                assert!(ui.min_rect().width() <= 531., "{:?}", ui.min_rect());
            });
            output.textures_delta.clear();
        }
    }
}

#[test]
fn resume_uses_the_current_sandbox() {
    let id = "12345678-1234-1234-1234-123456789abc";
    for (edit, mode) in [(false, "read-only"), (true, "workspace-write")] {
        assert_eq!(resume_args(edit, id).unwrap(), ["resume", "--sandbox", mode, id]);
    }
    assert!(resume_args(true, "--last").is_none());
}
