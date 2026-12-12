//! File ▸ Export: the dialog's state and rules (headless, tested) and its
//! drawing.
//!
//! The dialog builds a [`voxy_export::ExportRequest`] and runs a
//! [`voxy_export::ExportJob`] on a background thread, rendering on the
//! viewport's GPU device with its own compositor. Exporting changes no
//! document, so nothing here goes through the command/undo system. The
//! settings are remembered for the session only (not in the preferences
//! and not in the project).

use std::path::PathBuf;
use std::sync::Arc;

use voxy_core::{CompId, Document};
use voxy_export::naming::{NamePattern, default_pattern};
use voxy_export::{
    ExportError, ExportGpu, ExportJob, ExportPlan, ExportRequest, Output, PngSettings, RangeChoice,
    SizeChoice,
};

use crate::state::EditorState;

/// Output formats, in the order the selector lists them. Only the PNG
/// sequence exists yet; the others are listed disabled so the dialog keeps
/// its place for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    #[default]
    PngSequence,
    Mp4,
    Gif,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::PngSequence, Format::Mp4, Format::Gif];

    pub fn label(self) -> &'static str {
        match self {
            Format::PngSequence => "PNG sequence",
            Format::Mp4 => "MP4 (H.264)",
            Format::Gif => "Animated GIF",
        }
    }

    /// Whether this build can write the format.
    pub fn available(self) -> bool {
        self == Format::PngSequence
    }

    /// Why a format cannot be chosen, for its tooltip.
    pub fn unavailable_reason(self) -> Option<&'static str> {
        (!self.available()).then_some("Coming soon: not in this version of voXY yet.")
    }
}

/// Which frames, as the dialog's radio buttons show them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RangeMode {
    #[default]
    WorkArea,
    Full,
    Custom,
}

/// Output size, as the dialog's selector shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SizeMode {
    #[default]
    Full,
    Percent,
    Width,
    Height,
}

impl SizeMode {
    pub const ALL: [SizeMode; 4] = [
        SizeMode::Full,
        SizeMode::Percent,
        SizeMode::Width,
        SizeMode::Height,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SizeMode::Full => "Composition size",
            SizeMode::Percent => "Scale (%)",
            SizeMode::Width => "Width (px)",
            SizeMode::Height => "Height (px)",
        }
    }
}

/// What the Export dialog shows and edits.
#[derive(Debug, Clone, PartialEq)]
pub struct Fields {
    pub comp: CompId,
    pub format: Format,
    pub range: RangeMode,
    /// Custom range, both frames included.
    pub first: i64,
    pub last: i64,
    pub size: SizeMode,
    pub percent: f64,
    pub width: u32,
    pub height: u32,
    pub folder: String,
    pub pattern: String,
    /// Number files by composition frame (`first` of the range) instead of
    /// [`Fields::start_number`].
    pub number_by_frame: bool,
    pub start_number: u64,
    pub overwrite: bool,
}

/// The dialog: its fields and, while exporting, the job.
#[derive(Debug)]
pub struct ExportDialog {
    pub fields: Fields,
    pub job: Option<ExportJob>,
    /// The outcome of the last run, shown until the next one.
    pub message: Option<(bool, String)>,
}

/// What the dialog would export, for the summary line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub frames: u64,
    pub size: (u32, u32),
    pub first_file: String,
    pub last_file: String,
}

impl Fields {
    /// Fresh fields for `comp`, writing next to the project when it is
    /// saved.
    pub fn new(doc: &Document, comp: CompId, folder: Option<PathBuf>) -> Self {
        let mut f = Fields {
            comp,
            format: Format::PngSequence,
            range: RangeMode::WorkArea,
            first: 0,
            last: 0,
            size: SizeMode::Full,
            percent: 50.0,
            width: 0,
            height: 0,
            folder: folder.map_or_else(String::new, |p| p.display().to_string()),
            pattern: String::new(),
            number_by_frame: true,
            start_number: 0,
            overwrite: false,
        };
        f.set_comp(doc, comp);
        f
    }

    /// Switches to `comp`: the custom range and the target sizes follow the
    /// new composition, and a default pattern follows its name.
    pub fn set_comp(&mut self, doc: &Document, comp: CompId) {
        let old_default = doc
            .comp(self.comp)
            .map(|c| default_pattern(&c.name))
            .filter(|_| self.comp != comp || self.pattern.is_empty());
        self.comp = comp;
        let Some(c) = doc.comp(comp) else {
            return;
        };
        if self.pattern.is_empty() || old_default.as_deref() == Some(self.pattern.as_str()) {
            self.pattern = default_pattern(&c.name);
        }
        if let Some(full) = voxy_export::range::full_range(c) {
            self.first = full.first;
            self.last = full.last;
        }
        self.width = c.width;
        self.height = c.height;
    }

    fn range_choice(&self) -> RangeChoice {
        match self.range {
            RangeMode::WorkArea => RangeChoice::WorkArea,
            RangeMode::Full => RangeChoice::Full,
            RangeMode::Custom => RangeChoice::Custom {
                first: self.first,
                last: self.last,
            },
        }
    }

    fn size_choice(&self) -> SizeChoice {
        match self.size {
            SizeMode::Full => SizeChoice::Full,
            SizeMode::Percent => SizeChoice::Percent(self.percent),
            SizeMode::Width => SizeChoice::Width(self.width),
            SizeMode::Height => SizeChoice::Height(self.height),
        }
    }

    /// The request these fields describe, with the start number resolved.
    pub fn request(&self, doc: &Document) -> Result<ExportRequest, ExportError> {
        if let Some(why) = self.format.unavailable_reason() {
            return Err(ExportError::Invalid(why.to_owned()));
        }
        let mut request = ExportRequest {
            comp: self.comp,
            range: self.range_choice(),
            size: self.size_choice(),
            output: Output::PngSequence(PngSettings {
                folder: PathBuf::from(self.folder.trim()),
                pattern: self.pattern.clone(),
                start_number: self.start_number,
                overwrite: self.overwrite,
            }),
        };
        let plan = ExportPlan::new(doc, &request)?;
        if self.number_by_frame {
            if plan.range.first < 0 {
                return Err(ExportError::Invalid(
                    "Frame numbers below 0 cannot name files; set a start number.".to_owned(),
                ));
            }
            let Output::PngSequence(png) = &mut request.output;
            png.start_number = plan.range.first as u64;
        }
        if self.folder.trim().is_empty() {
            return Err(ExportError::Invalid("Choose an output folder.".to_owned()));
        }
        Ok(request)
    }

    /// What would be written, or why nothing can be. Files on disk are
    /// checked only when the export starts.
    pub fn preview(&self, doc: &Document) -> Result<Preview, ExportError> {
        let request = self.request(doc)?;
        let plan = ExportPlan::new(doc, &request)?;
        let Output::PngSequence(png) = &request.output;
        let pattern = NamePattern::parse(&png.pattern, "png")?;
        let frames = plan.range.len();
        Ok(Preview {
            frames,
            size: plan.size,
            first_file: pattern.file_name(png.start_number),
            last_file: pattern.file_name(png.start_number + frames - 1),
        })
    }
}

impl ExportDialog {
    pub fn new(fields: Fields) -> Self {
        ExportDialog {
            fields,
            job: None,
            message: None,
        }
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    /// Starts exporting. Problems found before the first frame (folder,
    /// existing files, size) are shown in the dialog.
    pub fn start(
        &mut self,
        doc: Arc<Document>,
        asset_root: Option<PathBuf>,
        gpu: ExportGpu,
        notify: Option<voxy_export::job::Notify>,
    ) {
        if self.running() {
            return;
        }
        self.message = None;
        let started = self
            .fields
            .request(&doc)
            .and_then(|r| ExportJob::start(gpu, doc, asset_root, &r, notify));
        match started {
            Ok(job) => self.job = Some(job),
            Err(e) => self.message = Some((false, e.to_string())),
        }
    }

    /// Picks up the job's result once it ends; returns the text for the
    /// status bar then.
    pub fn poll(&mut self) -> Option<String> {
        let job = self.job.as_mut()?;
        let result = job.poll()?;
        let text = match result {
            Ok(s) if s.cancelled => (
                true,
                format!(
                    "Export cancelled after {} frame(s); the files written are complete.",
                    s.frames
                ),
            ),
            Ok(s) => {
                let mut t = format!("Exported {} frame(s).", s.frames);
                for w in &s.warnings {
                    t.push(' ');
                    t.push_str(w);
                }
                (true, t)
            }
            Err(e) => (false, format!("Export failed: {e}")),
        };
        self.job = None;
        self.message = Some(text.clone());
        Some(text.1)
    }
}

impl EditorState {
    /// File ▸ Export: opens the dialog on the active composition, keeping
    /// the settings of the last export in this session.
    pub fn open_export_dialog(&mut self) {
        if self.export.is_some() {
            return;
        }
        let doc = self.history.current().clone();
        let Some(comp) = self.comp_id().or(doc.main_comp) else {
            self.info(crate::actions::NEEDS_COMP);
            return;
        };
        let fields = match self.export_memory.take() {
            Some(mut f) if doc.comp(f.comp).is_some() || doc.comp(comp).is_some() => {
                f.set_comp(&doc, comp);
                f
            }
            _ => Fields::new(&doc, comp, self.asset_root()),
        };
        self.export = Some(ExportDialog::new(fields));
    }

    /// Closes the dialog (not while it is exporting) and remembers its
    /// settings for the next time.
    pub fn close_export_dialog(&mut self) {
        if self.export.as_ref().is_some_and(ExportDialog::running) {
            return;
        }
        if let Some(d) = self.export.take() {
            self.export_memory = Some(d.fields);
        }
    }
}

// ---------------------------------------------------------------- drawing

/// Draws the dialog if it is open. `gpu` is the viewport's device; without
/// it (no GPU) the dialog says exporting is unavailable.
pub fn show(ctx: &egui::Context, state: &mut EditorState, gpu: Option<ExportGpu>) {
    let Some(mut dialog) = state.export.take() else {
        return;
    };
    if let Some(text) = dialog.poll() {
        let ok = dialog.message.as_ref().is_some_and(|m| m.0);
        if ok {
            state.info(text);
        } else {
            state.error(text);
        }
    }
    if dialog.running() {
        // Keep the progress bar moving even if no frame notifies.
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let doc = state.history.current().clone();
    let mut close = false;
    let mut start = false;
    let mut pick = false;
    egui::Modal::new(egui::Id::new("voxy-export")).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.heading("Export");
        ui.add_space(4.0);
        let running = dialog.running();
        ui.add_enabled_ui(!running, |ui| {
            pick = fields_ui(ui, &doc, &mut dialog.fields);
        });
        ui.separator();
        let preview = dialog.fields.preview(&doc);
        match &preview {
            Ok(p) => {
                ui.label(format!(
                    "{} frame(s) at {}×{}: {} … {}",
                    p.frames, p.size.0, p.size.1, p.first_file, p.last_file
                ));
            }
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e.to_string());
            }
        }
        if let Some(job) = &dialog.job {
            let (done, total) = job.progress();
            ui.add(
                egui::ProgressBar::new(job.fraction())
                    .text(format!("{done} of {total} frames"))
                    .show_percentage(),
            );
        } else if let Some((ok, text)) = &dialog.message {
            if *ok {
                ui.label(text);
            } else {
                ui.colored_label(ui.visuals().error_fg_color, text);
            }
        }
        ui.add_space(6.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(job) = &dialog.job {
                let label = if job.is_cancelling() {
                    "Cancelling…"
                } else {
                    "Cancel"
                };
                if ui
                    .add_enabled(!job.is_cancelling(), egui::Button::new(label))
                    .clicked()
                {
                    job.cancel();
                }
            } else {
                let can = preview.is_ok() && gpu.is_some();
                let button = ui.add_enabled(can, egui::Button::new("Export"));
                let button = if gpu.is_none() {
                    button
                        .on_disabled_hover_text("Exporting needs the GPU, which is not available.")
                } else {
                    button
                };
                if button.clicked() {
                    start = true;
                }
                if ui.button("Close").clicked() {
                    close = true;
                }
            }
        });
    });
    if start && let Some(gpu) = gpu {
        let repaint = ctx.clone();
        dialog.start(
            doc,
            state.asset_root(),
            gpu,
            Some(Arc::new(move || repaint.request_repaint())),
        );
    }
    if pick {
        let start_dir = PathBuf::from(dialog.fields.folder.trim());
        if let Some(dir) = state.dialogs.pick_folder(Some(&start_dir)) {
            dialog.fields.folder = dir.display().to_string();
        }
    }
    let escape = !dialog.running() && ctx.input(|i| i.key_pressed(egui::Key::Escape));
    state.export = Some(dialog);
    if close || escape {
        state.close_export_dialog();
    }
}

/// Lays out the fields; returns whether "Choose…" was clicked.
fn fields_ui(ui: &mut egui::Ui, doc: &Document, f: &mut Fields) -> bool {
    let mut pick = false;
    egui::Grid::new("voxy-export-grid")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Composition");
            let current = doc.comp(f.comp).map_or("—", |c| c.name.as_str()).to_owned();
            let mut chosen = None;
            egui::ComboBox::from_id_salt("voxy-export-comp")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for c in doc.comps.values() {
                        if ui.selectable_label(c.id == f.comp, &c.name).clicked() {
                            chosen = Some(c.id);
                        }
                    }
                });
            if let Some(id) = chosen {
                f.set_comp(doc, id);
            }
            ui.end_row();

            ui.label("Format");
            egui::ComboBox::from_id_salt("voxy-export-format")
                .selected_text(f.format.label())
                .show_ui(ui, |ui| {
                    for fmt in Format::ALL {
                        let label = match fmt.unavailable_reason() {
                            Some(_) => format!("{} (coming soon)", fmt.label()),
                            None => fmt.label().to_owned(),
                        };
                        let r = ui.add_enabled(
                            fmt.available(),
                            egui::Button::selectable(f.format == fmt, label),
                        );
                        let r = match fmt.unavailable_reason() {
                            Some(why) => r.on_disabled_hover_text(why),
                            None => r,
                        };
                        if r.clicked() {
                            f.format = fmt;
                        }
                    }
                });
            ui.end_row();

            ui.label("Frames");
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut f.range, RangeMode::WorkArea, "Work area");
                    ui.radio_value(&mut f.range, RangeMode::Full, "Whole composition");
                    ui.radio_value(&mut f.range, RangeMode::Custom, "Custom");
                });
                if f.range == RangeMode::Custom {
                    ui.horizontal(|ui| {
                        ui.label("From");
                        ui.add(egui::DragValue::new(&mut f.first).speed(0.2));
                        ui.label("to");
                        ui.add(egui::DragValue::new(&mut f.last).speed(0.2));
                    });
                }
            });
            ui.end_row();

            ui.label("Size");
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("voxy-export-size")
                    .selected_text(f.size.label())
                    .show_ui(ui, |ui| {
                        for m in SizeMode::ALL {
                            ui.selectable_value(&mut f.size, m, m.label());
                        }
                    });
                match f.size {
                    SizeMode::Full => {}
                    SizeMode::Percent => {
                        ui.add(
                            egui::DragValue::new(&mut f.percent)
                                .range(1.0..=voxy_export::size::MAX_PERCENT)
                                .suffix(" %"),
                        );
                    }
                    SizeMode::Width => {
                        ui.add(egui::DragValue::new(&mut f.width).range(1..=u32::MAX));
                    }
                    SizeMode::Height => {
                        ui.add(egui::DragValue::new(&mut f.height).range(1..=u32::MAX));
                    }
                }
            });
            ui.end_row();

            ui.label("Folder");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut f.folder).desired_width(300.0));
                if ui.button("Choose…").clicked() {
                    pick = true;
                }
            });
            ui.end_row();

            ui.label("File names");
            ui.add(egui::TextEdit::singleline(&mut f.pattern).desired_width(300.0))
                .on_hover_text("A run of # marks the frame number, padded with zeros.");
            ui.end_row();

            ui.label("Numbering");
            ui.horizontal(|ui| {
                ui.checkbox(&mut f.number_by_frame, "Use frame numbers");
                ui.add_enabled_ui(!f.number_by_frame, |ui| {
                    ui.label("Start at");
                    ui.add(
                        egui::DragValue::new(&mut f.start_number)
                            .range(0..=voxy_export::png::MAX_START_NUMBER),
                    );
                });
            });
            ui.end_row();

            ui.label("");
            ui.checkbox(&mut f.overwrite, "Replace existing files");
            ui.end_row();
        });
    pick
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxy_core::{CompSettings, FrameRate, WorkArea};

    fn doc() -> Document {
        Document::with_comp(
            "Main/Comp",
            CompSettings {
                name: "Main/Comp".to_owned(),
                width: 320,
                height: 180,
                frame_rate: FrameRate::FPS_30,
                duration: FrameRate::FPS_30.frame_to_time(60),
                ..CompSettings::default()
            },
        )
    }

    fn fields(d: &Document) -> Fields {
        let mut f = Fields::new(d, d.main_comp.unwrap(), Some(PathBuf::from("/out")));
        f.folder = "/out".to_owned();
        f
    }

    #[test]
    fn defaults_cover_the_work_area_at_full_size_with_frame_numbers() {
        let d = doc();
        let f = fields(&d);
        assert_eq!(f.pattern, "Main_Comp_#####.png");
        assert_eq!((f.first, f.last), (0, 59));
        assert_eq!((f.width, f.height), (320, 180));
        assert!(!f.overwrite);
        let p = f.preview(&d).unwrap();
        assert_eq!(p.frames, 60);
        assert_eq!(p.size, (320, 180));
        assert_eq!(p.first_file, "Main_Comp_00000.png");
        assert_eq!(p.last_file, "Main_Comp_00059.png");
    }

    #[test]
    fn range_size_and_numbering_follow_the_fields() {
        let mut d = doc();
        let comp = d.main_comp.unwrap();
        let mut c = (**d.comps.get(&comp).unwrap()).clone();
        c.work_area = Some(WorkArea {
            start: FrameRate::FPS_30.frame_to_time(10),
            end: FrameRate::FPS_30.frame_to_time(20),
        });
        Arc::make_mut(&mut d.comps).insert(comp, Arc::new(c));
        let mut f = fields(&d);
        let p = f.preview(&d).unwrap();
        assert_eq!(
            (p.frames, p.first_file.as_str()),
            (10, "Main_Comp_00010.png")
        );

        f.number_by_frame = false;
        f.start_number = 1;
        f.pattern = "x_###".to_owned();
        f.range = RangeMode::Custom;
        f.first = 5;
        f.last = 7;
        f.size = SizeMode::Width;
        f.width = 160;
        let p = f.preview(&d).unwrap();
        assert_eq!(p.frames, 3);
        assert_eq!(p.size, (160, 90));
        assert_eq!(
            (p.first_file.as_str(), p.last_file.as_str()),
            ("x_001.png", "x_003.png")
        );

        f.range = RangeMode::Full;
        assert_eq!(f.preview(&d).unwrap().frames, 60);
    }

    #[test]
    fn invalid_fields_explain_themselves() {
        let d = doc();
        let mut f = fields(&d);
        f.folder = "  ".to_owned();
        assert!(f.preview(&d).unwrap_err().to_string().contains("folder"));
        f.folder = "/out".to_owned();
        f.pattern = "nohash".to_owned();
        assert!(f.preview(&d).unwrap_err().to_string().contains('#'));
        f.pattern = "ok_#".to_owned();
        f.range = RangeMode::Custom;
        f.first = 10;
        f.last = 2;
        assert!(f.preview(&d).is_err());
        f.range = RangeMode::WorkArea;
        f.size = SizeMode::Percent;
        f.percent = 0.0;
        assert!(f.preview(&d).is_err());
        f.size = SizeMode::Full;
        assert!(f.preview(&d).is_ok());
        f.format = Format::Mp4;
        assert!(
            f.preview(&d)
                .unwrap_err()
                .to_string()
                .contains("Coming soon")
        );
    }

    #[test]
    fn only_png_sequences_are_offered_now() {
        let available: Vec<Format> = Format::ALL.into_iter().filter(|f| f.available()).collect();
        assert_eq!(available, [Format::PngSequence]);
        assert!(Format::Gif.unavailable_reason().is_some());
        assert!(Format::PngSequence.unavailable_reason().is_none());
    }

    #[test]
    fn switching_composition_updates_range_size_and_default_name() {
        let mut d = doc();
        let id = d.add_comp(CompSettings {
            name: "Second".to_owned(),
            width: 100,
            height: 50,
            frame_rate: FrameRate::FPS_24,
            duration: FrameRate::FPS_24.frame_to_time(12),
            ..CompSettings::default()
        });
        let mut f = fields(&d);
        f.set_comp(&d, id);
        assert_eq!(f.pattern, "Second_#####.png");
        assert_eq!((f.first, f.last), (0, 11));
        assert_eq!((f.width, f.height), (100, 50));
        // A pattern the user typed is kept.
        f.pattern = "mine_##".to_owned();
        f.set_comp(&d, d.main_comp.unwrap());
        assert_eq!(f.pattern, "mine_##");
    }

    #[test]
    fn dialog_state_opens_closes_and_remembers() {
        let mut state = EditorState::new(doc());
        state.open_export_dialog();
        let d = state.export.as_mut().unwrap();
        assert!(!d.running());
        d.fields.pattern = "kept_###".to_owned();
        d.fields.overwrite = true;
        state.close_export_dialog();
        assert!(state.export.is_none());
        state.open_export_dialog();
        let f = &state.export.as_ref().unwrap().fields;
        assert_eq!(f.pattern, "kept_###");
        assert!(f.overwrite);
    }

    #[test]
    fn a_second_open_keeps_the_dialog() {
        let mut state = EditorState::new(doc());
        state.open_export_dialog();
        // A second open keeps the same dialog.
        state.export.as_mut().unwrap().fields.first = 3;
        state.open_export_dialog();
        assert_eq!(state.export.as_ref().unwrap().fields.first, 3);
    }
}
