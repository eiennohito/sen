use super::*;
use image::imageops::FilterType;
use std::cell::Cell;
use std::path::PathBuf;

type Reload = Rc<dyn Fn(&str)>;
type ScaledKey = (PathBuf, u32, u32, FitMode, ScaleQuality);

const SCALED_MEM_LIMIT: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ScaleQuality {
    High,   // Lanczos3 (avatars, stickers, inline emoji, paid reactions)
    Medium, // CatmullRom (photos, videos, Rich banners, reply/preview thumbnails)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum FitMode {
    Contain,
    Cover,
}

#[derive(Clone)]
pub(crate) struct Images {
    paths: Rc<RefCell<HashMap<String, PathBuf>>>,
    requests: Rc<RefCell<Option<Reload>>>,
    failures: Rc<RefCell<HashMap<String, Failure>>>,
    scale_hundredths: Rc<Cell<u32>>,
    text_size: Rc<Cell<i32>>,
    scaled_cache: Rc<RefCell<HashMap<ScaledKey, slint::Image>>>,
}
impl Default for Images {
    fn default() -> Self {
        Self {
            paths: Default::default(),
            requests: Default::default(),
            failures: Default::default(),
            scale_hundredths: Rc::new(Cell::new(100)),
            text_size: Rc::new(Cell::new(15)),
            scaled_cache: Default::default(),
        }
    }
}
impl Images {
    pub fn scale(&self) -> f32 {
        self.scale_hundredths.get() as f32 / 100.0
    }
    pub fn set_scale(&self, scale: f32) -> bool {
        if !scale.is_finite() {
            return false;
        }
        let quantized = (scale.clamp(0.5, 4.0) * 100.0).round() as u32;
        if self.scale_hundredths.get() == quantized {
            return false;
        }
        self.scale_hundredths.set(quantized);
        self.scaled_cache.borrow_mut().clear();
        true
    }
    pub fn set_text_size(&self, size: i32) -> bool {
        let size = size.clamp(13, 32);
        if self.text_size.get() == size {
            return false;
        }
        self.text_size.set(size);
        true
    }
    fn drop_scaled_for(&self, path: &std::path::Path) {
        self.scaled_cache.borrow_mut().retain(|(p, ..), _| p != path);
    }
    fn save_scaled_sidecar(sidecar: &std::path::Path, image: &image::RgbaImage) {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let Some(dir) = sidecar.parent() else {
            return;
        };
        if std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .is_err()
        {
            return;
        }
        let Some(name) = sidecar.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        let part = dir.join(format!(".{name}.{}.part", std::process::id()));
        let mut bytes = std::io::Cursor::new(Vec::new());
        if image.write_to(&mut bytes, image::ImageFormat::Png).is_err() {
            return;
        }
        let result = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&part)
            .and_then(|mut file| {
                use std::io::Write;
                file.write_all(bytes.get_ref())
            })
            .and_then(|()| std::fs::rename(&part, sidecar));
        if result.is_err() {
            let _ = std::fs::remove_file(&part);
        }
    }
    pub fn scaled_from_path(
        &self,
        path: &std::path::Path,
        logical_w: f32,
        logical_h: f32,
        mode: FitMode,
        quality: ScaleQuality,
    ) -> Option<slint::Image> {
        let scale = self.scale();
        let pw = (logical_w * scale).round().max(1.0) as u32;
        let ph = (logical_h * scale).round().max(1.0) as u32;
        let key = (path.to_path_buf(), pw, ph, mode, quality);
        if let Some(image) = self.scaled_cache.borrow().get(&key) {
            return Some(image.clone());
        }
        let tag = match (mode, quality) {
            (FitMode::Contain, ScaleQuality::High) => "ch",
            (FitMode::Contain, ScaleQuality::Medium) => "cm",
            (FitMode::Cover, ScaleQuality::High) => "vh",
            (FitMode::Cover, ScaleQuality::Medium) => "vm",
        };
        let sidecar = sen::client::desktop::assets::scaled_cache_path(path, pw, ph, tag);
        if let Some(sidecar_path) = sidecar.as_ref()
            && sidecar_path.is_file()
            && let Ok(image) = slint::Image::load_from_path(sidecar_path)
        {
            let mut cache = self.scaled_cache.borrow_mut();
            if cache.len() >= SCALED_MEM_LIMIT {
                cache.clear();
            }
            cache.insert(key, image.clone());
            return Some(image);
        }
        let raw = sen::images::open_rgba(path).ok()?;
        let no_resize = match mode {
            FitMode::Contain => raw.width() <= pw && raw.height() <= ph,
            FitMode::Cover => {
                raw.width() <= pw
                    && raw.height() <= ph
                    && u64::from(raw.width()) * u64::from(ph)
                        == u64::from(raw.height()) * u64::from(pw)
            }
        };
        let image = if no_resize {
            slint::Image::load_from_path(path).ok()?
        } else {
            let filter = match quality {
                ScaleQuality::High => FilterType::Lanczos3,
                ScaleQuality::Medium => FilterType::CatmullRom,
            };
            let resized = match mode {
                FitMode::Contain => {
                    let (tw, th) = sen::images::fit_contain(raw.width(), raw.height(), pw, ph);
                    sen::images::resize_rgba(&raw, tw, th, filter)
                }
                FitMode::Cover => sen::images::resize_cover(&raw, pw, ph, filter),
            };
            if let Some(sidecar_path) = sidecar.as_ref() {
                Self::save_scaled_sidecar(sidecar_path, &resized);
            }
            slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                resized.as_raw(),
                resized.width(),
                resized.height(),
            ))
        };
        let mut cache = self.scaled_cache.borrow_mut();
        if cache.len() >= SCALED_MEM_LIMIT {
            cache.clear();
        }
        cache.insert(key, image.clone());
        Some(image)
    }
    pub fn scaled(
        &self,
        key: &str,
        logical_w: f32,
        logical_h: f32,
        mode: FitMode,
        quality: ScaleQuality,
    ) -> Option<slint::Image> {
        let path = self.paths.borrow().get(key)?.clone();
        if !path.is_file() {
            self.paths.borrow_mut().remove(key);
            self.drop_scaled_for(&path);
            if let Some(reload) = self.requests.borrow().as_ref() {
                reload(key);
            }
            return None;
        }
        self.scaled_from_path(&path, logical_w, logical_h, mode, quality)
    }
    pub fn avatar_key(&self, key: &str, logical_px: f32) -> Option<slint::Image> {
        self.scaled(key, logical_px, logical_px, FitMode::Cover, ScaleQuality::High)
    }
    pub fn avatar(&self, asset: Option<&Asset>, logical_px: f32) -> slint::Image {
        asset
            .and_then(|a| self.avatar_key(&a.key(), logical_px))
            .unwrap_or_default()
    }
    pub fn sticker(&self, asset: Option<&Asset>, logical_w: f32, logical_h: f32) -> slint::Image {
        asset
            .and_then(|a| self.scaled(&a.key(), logical_w, logical_h, FitMode::Contain, ScaleQuality::High))
            .unwrap_or_default()
    }
    pub fn small_scaled(
        &self,
        key: &str,
        logical_w: f32,
        logical_h: f32,
        mode: FitMode,
    ) -> Option<slint::Image> {
        let path = self.paths.borrow().get(key)?.clone();
        if !path.is_file() {
            self.paths.borrow_mut().remove(key);
            self.drop_scaled_for(&path);
            if let Some(reload) = self.requests.borrow().as_ref() {
                reload(key);
            }
            return None;
        }
        let scale = self.scale();
        let fits_small = (logical_w * scale).round() <= 64.0 && (logical_h * scale).round() <= 64.0;
        if fits_small {
            let small = sen::client::desktop::assets::small_path(&path);
            if small.is_file() {
                return self.scaled_from_path(&small, logical_w, logical_h, mode, ScaleQuality::Medium);
            }
            if let Some(reload) = self.requests.borrow().as_ref() {
                reload(key);
            }
        }
        self.scaled_from_path(&path, logical_w, logical_h, mode, ScaleQuality::Medium)
    }
    pub fn load_reactions(&self, root: &std::path::Path) {
        let Ok(entries) = std::fs::read_dir(root.join("static/media")) else {
            return;
        };
        let paths: Vec<_> = entries
            .filter_map(|entry| entry.ok())
            .map(|e| e.path())
            .collect();
        // The extension's LX table maps protocol types to these artwork numbers.
        for (id, artwork) in [
            (2, 1003),
            (3, 1001),
            (4, 1002),
            (5, 1004),
            (6, 1006),
            (7, 1005),
        ] {
            let prefix = format!("icon_{artwork}_32x32.");
            if let Some(path) = paths.iter().find(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
                    && path.extension().is_some_and(|ext| ext == "svg")
            }) {
                self.insert(format!("reaction:{id}"), path.clone());
            }
        }
    }
    pub fn reaction(&self, reaction: &mut ReactionRow) {
        reaction.picture = if reaction.id > 0 {
            self.paths
                .borrow()
                .get(&format!("reaction:{}", reaction.id))
                .and_then(|path| slint::Image::load_from_path(path).ok())
        } else {
            self.scaled(
                reaction.image_key.as_str(),
                20.0,
                20.0,
                FitMode::Contain,
                ScaleQuality::High,
            )
        }
        .unwrap_or_default();
        reaction.has_picture = reaction.picture.size().width > 0;
    }
    pub fn on_missing(&self, reload: impl Fn(&str) + 'static) {
        *self.requests.borrow_mut() = Some(Rc::new(reload));
    }
    pub fn insert(&self, key: String, path: PathBuf) {
        self.failures.borrow_mut().remove(&key);
        self.drop_scaled_for(&path);
        if let Some(previous) = self.paths.borrow_mut().insert(key, path) {
            self.drop_scaled_for(&previous);
        }
    }
    #[allow(dead_code)]
    pub fn small(&self, key: &str) -> Option<slint::Image> {
        let path = self
            .paths
            .borrow()
            .get(key)
            .map(|path| sen::client::desktop::assets::small_path(path))?;
        if path.is_file() {
            return slint::Image::load_from_path(&path).ok();
        }
        if let Some(reload) = self.requests.borrow().as_ref() {
            reload(key);
        }
        self.get(key)
    }
    pub fn get(&self, key: &str) -> Option<slint::Image> {
        let path = self.paths.borrow().get(key)?.clone();
        if path.is_file() {
            return slint::Image::load_from_path(&path).ok();
        }
        self.paths.borrow_mut().remove(key);
        self.drop_scaled_for(&path);
        if let Some(reload) = self.requests.borrow().as_ref() {
            reload(key);
        }
        None
    }
    pub fn picture(&self, asset: Option<&Asset>) -> slint::Image {
        asset.and_then(|a| self.get(&a.key())).unwrap_or_default()
    }
    pub fn failed(&self, key: String, failure: Failure) {
        if let Some(previous) = self.paths.borrow_mut().remove(&key) {
            self.drop_scaled_for(&previous);
        }
        self.failures.borrow_mut().insert(key, failure);
    }
    pub fn failure(&self, key: &str) -> Option<Failure> {
        self.failures.borrow().get(key).copied()
    }
    pub fn take_retryable_failures(&self, mut keep: impl FnMut(&str) -> bool) -> Vec<String> {
        let mut failures = self.failures.borrow_mut();
        let keys: Vec<String> = failures
            .iter()
            .filter(|(key, failure)| failure.retry_read() && keep(key))
            .map(|(key, _)| key.clone())
            .collect();
        for key in &keys {
            failures.remove(key);
        }
        keys
    }
    pub fn runs(&self, runs: Vec<RichRun>) -> ModelRc<RichRun> {
        let px = (self.text_size.get() as f32 * 1.4).round();
        ModelRc::new(VecModel::from(
            runs.into_iter()
                .map(|mut run| {
                    run.picture = self
                        .scaled(
                            run.image_key.as_str(),
                            px,
                            px,
                            FitMode::Contain,
                            ScaleQuality::High,
                        )
                        .unwrap_or_default();
                    run.has_picture = run.picture.size().width > 0
                        && self.failure(run.image_key.as_str()).is_none();
                    run
                })
                .collect::<Vec<_>>(),
        ))
    }
    pub fn map<K: Ord + Clone + 'static, T: Clone + 'static, R: Clone + 'static>(
        &self,
        model: Rc<KeyedModel<K, T>>,
        map: fn(T, &Images) -> R,
    ) -> ModelRc<R> {
        let images = self.clone();
        ModelRc::new(slint::MapModel::new(model, move |data| map(data, &images)))
    }
}

impl Presenter {
    pub fn patch_asset(&mut self, ui: &AppWindow, state: &AppState, key: &str) {
        let conversation = ui.global::<ConversationState>();
        let detail = ui.global::<DetailState>();
        self.messages.asset_changed(key);
        self.chats.asset_changed(key);
        self.friends.asset_changed(key);
        self.members.asset_changed(key);
        self.compose_friends.asset_changed(key);
        self.compose_selected.asset_changed(key);
        self.sticker_tabs.asset_changed(key);
        self.sticker_items.asset_changed(key);
        if state
            .self_contact
            .avatar
            .as_ref()
            .is_some_and(|a| a.key() == key)
            && let Some(image) = self.images.avatar_key(key, 32.0)
        {
            ui.global::<ShellState>().set_account_avatar(image);
        }
        if state
            .selected
            .as_ref()
            .and_then(|id| chats::chat_avatar(state, id))
            .is_some_and(|a| a.key() == key)
            && let Some(image) = self.images.avatar_key(key, 32.0)
        {
            conversation.set_chat_avatar(image);
        }
        let avatar = match state.detail_page() {
            Some(DetailPage::Profile(id)) => detail::profile_avatar(state, id),
            Some(DetailPage::GroupInfo(id)) => detail::profile_avatar(state, &id.0),
            _ => None,
        };
        if avatar.is_some_and(|a| a.key() == key)
            && let Some(image) = self.images.avatar_key(key, 96.0)
        {
            detail.set_profile_avatar(image);
        }
        if state
            .composer_reply
            .as_ref()
            .and_then(|r| state.reply_target(&r.message_id))
            .and_then(|m| m.body.image())
            .is_some_and(|a| a.key() == key)
        {
            self.present_quote(ui, state);
        }
    }
    pub fn refresh_scaled_images(&mut self, ui: &AppWindow, state: &AppState) {
        self.messages.all_assets_changed();
        self.chats.all_assets_changed();
        self.friends.all_assets_changed();
        self.members.all_assets_changed();
        self.compose_friends.all_assets_changed();
        self.compose_selected.all_assets_changed();
        self.sticker_tabs.all_assets_changed();
        self.sticker_items.all_assets_changed();
        ui.global::<ShellState>()
            .set_account_avatar(self.images.avatar(state.self_contact.avatar.as_ref(), 32.0));
        if let Some(id) = &state.selected {
            let avatar = chats::chat_avatar(state, id);
            ui.global::<ConversationState>().set_chat_avatar(
                avatar
                    .and_then(|a| self.images.avatar_key(&a.key(), 32.0))
                    .unwrap_or_default(),
            );
        }
        let detail_avatar = match state.detail_page() {
            Some(DetailPage::Profile(id)) => detail::profile_avatar(state, id),
            Some(DetailPage::GroupInfo(id)) => detail::profile_avatar(state, &id.0),
            _ => None,
        };
        if let Some(avatar) = detail_avatar {
            ui.global::<DetailState>()
                .set_profile_avatar(self.images.avatar(Some(&avatar), 96.0));
        }
        self.present_quote(ui, state);
    }
    pub fn request_status_assets(&self, assets: &mut crate::assets::Assets, sender: &Sender) {
        for asset in &self.status_assets {
            if assets.request(asset) {
                sender.send(Intent::Asset(asset.clone()));
            }
        }
    }
}

pub(super) fn content_assets(content: &Content) -> Vec<String> {
    content
        .image()
        .into_iter()
        .map(|a| a.key())
        .chain(
            content
                .spans()
                .iter()
                .filter_map(Asset::inline_emoji)
                .map(|a| a.key()),
        )
        .collect()
}

pub(super) fn asset_key(asset: Option<&Asset>) -> slint::SharedString {
    asset.map(|a| a.key()).unwrap_or_default().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_from_path_writes_dpi_specific_sidecars_and_resets_on_scale_change() {
        let dir = sen::test_support::TempDir::new("scaled-sidecars");
        std::fs::create_dir_all(&dir.0).unwrap();
        let raw = dir.0.join("avatar123-hash.png");
        image::RgbaImage::from_pixel(192, 192, image::Rgba([40, 120, 200, 255]))
            .save(&raw)
            .unwrap();
        let images = Images::default();
        assert_eq!(images.scale(), 1.0);
        let img1x = images
            .scaled_from_path(&raw, 32.0, 32.0, FitMode::Cover, ScaleQuality::High)
            .unwrap();
        assert_eq!((img1x.size().width, img1x.size().height), (32, 32));
        let sidecar1x =
            sen::client::desktop::assets::scaled_cache_path(&raw, 32, 32, "vh").unwrap();
        assert!(sidecar1x.is_file(), "1x sidecar must be persisted");

        assert!(images.set_scale(2.0));
        assert!(!images.set_scale(2.0));
        let img2x = images
            .scaled_from_path(&raw, 32.0, 32.0, FitMode::Cover, ScaleQuality::High)
            .unwrap();
        assert_eq!((img2x.size().width, img2x.size().height), (64, 64));
        let sidecar2x =
            sen::client::desktop::assets::scaled_cache_path(&raw, 64, 64, "vh").unwrap();
        assert!(sidecar2x.is_file(), "2x sidecar must be persisted");
        assert!(sidecar1x.is_file(), "1x sidecar must remain cached");
        assert_eq!(image::open(&sidecar1x).unwrap().width(), 32);
        assert_eq!(image::open(&sidecar2x).unwrap().width(), 64);
    }
}
