//! All file work happens on one background thread, so the window never freezes
//! and no two operations can overlap. The window only sends commands and draws
//! the latest `State`.

use crate::config::Config;
use crate::decal::{self, Item, Overlay};
use crate::library::{Hud, Library, OnConflict, Staged, key};
use crate::model::{Class, Model};
use crate::picture::{self, Fit};
use crate::spray::{self, Spray};
use crate::steam;
use crate::vpk::GameFiles;
use image::RgbaImage;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// `None` is the default TF2 HUD.
pub type Target = Option<PathBuf>;

#[derive(Debug)]
pub enum Command {
    Add(Vec<PathBuf>),
    /// Answer to `State::conflict`; `None` skips that HUD.
    Resolve(Option<OnConflict>),
    Switch(Target),
    CancelPending,
    Rename(PathBuf, String),
    Remove(PathBuf),
    NotAHud(PathBuf),
    SetTf2Dir(PathBuf),
    AddSprays(Vec<PathBuf>, Fit),
    RemoveSpray(PathBuf),
    /// Pictures for the item decal tab. Kept in memory only.
    LoadPictures(Vec<PathBuf>),
    LoadItem(Item),
    /// A cosmetic as one class wears it.
    LoadWorn(Item, Class),
    SavePicture { to: PathBuf, picture: Box<RgbaImage>, item: Item },
    /// Put this picture on an item in its own colors.
    SetLayer(Item, Box<RgbaImage>),
    DismissTutorial,
    /// Look for decal pictures to clear, so the person can be asked first.
    FindLayers,
    ClearLayers(Vec<PathBuf>),
    KeepLayers,
    ForgetPictures,
    Say(Message),
    ClearMessage,
}

/// Big shared data that only counts as changed when it's replaced.
#[derive(Debug)]
pub struct Shared<T>(pub Arc<T>, u64);

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), self.1)
    }
}

impl<T> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        self.1 == other.1
    }
}

impl<T> Shared<T> {
    pub fn new(value: T) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // Steps of 8 leave room to number the pictures inside one of these.
        Self(Arc::new(value), NEXT.fetch_add(8, Ordering::Relaxed))
    }
    /// Never reused, unlike a memory address.
    pub fn id(&self) -> u64 {
        self.1
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tutorial {
    pub item: Item,
    /// The picture to choose in the Decal Tool, and the folder it's in.
    pub pick: &'static str,
    pub folder: PathBuf,
    /// Another folder in `tf/custom` whose copy TF2 would read first.
    pub beaten_by: Option<String>,
}

/// What the 3D preview needs. Missing if the game files couldn't be read.
pub struct ItemFiles {
    pub model: Option<Arc<Model>>,
    pub overlay: Option<Overlay>,
    /// For a class's Flair!: how many buttons show each quarter of the picture.
    pub shown: [usize; 4],
}

impl std::fmt::Debug for ItemFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "ItemFiles({})", self.model.is_some())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub text: String,
    pub is_error: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// How to apply the full color picture that was just put in place.
    pub tutorial: Option<Tutorial>,
    /// Decal pictures found in TF2's folders, waiting for a yes to clear them.
    pub layers: Option<Vec<PathBuf>>,
    pub ready: bool,
    pub tf2: Option<PathBuf>,
    pub huds: Vec<Hud>,
    pub running: bool,
    /// Chosen while TF2 was open; applied as soon as it closes.
    pub pending: Option<Target>,
    pub busy: Option<String>,
    pub message: Option<Message>,
    /// A HUD being added has the same name as this existing one.
    pub conflict: Option<String>,
    pub sprays: Vec<Spray>,
    pub thumbnails: HashMap<PathBuf, Shared<RgbaImage>>,
    pub pictures: Option<Shared<Vec<RgbaImage>>>,
    pub items: HashMap<Item, Shared<ItemFiles>>,
    pub worn: Option<((Item, Class), Shared<ItemFiles>)>,
}

pub type SharedState = Arc<Mutex<State>>;
pub type RunningCheck = Box<dyn FnMut(&Path) -> bool + Send>;

pub fn start(repaint: impl Fn() + Send + 'static) -> (Sender<Command>, SharedState) {
    let mut watch = steam::GameWatch::default();
    start_with(Config::load(), Box::new(move |dir| watch.is_running(dir)), repaint)
}

pub fn start_with(
    config: Config,
    is_running: RunningCheck,
    repaint: impl Fn() + Send + 'static,
) -> (Sender<Command>, SharedState) {
    let (tx, rx) = channel();
    let shared = SharedState::default();
    let worker = Worker {
        shared: shared.clone(),
        state: State::default(),
        repaint: Box::new(repaint),
        is_running,
        config,
        library: None,
        waiting: VecDeque::new(),
        game_files: None,
        thumbnail_dates: HashMap::new(),
    };
    std::thread::spawn(move || worker.run(rx));
    (tx, shared)
}

struct Worker {
    shared: SharedState,
    state: State,
    repaint: Box<dyn Fn() + Send>,
    is_running: RunningCheck,
    config: Config,
    library: Option<Library>,
    /// Staged HUDs whose name is taken, waiting for an answer.
    waiting: VecDeque<Staged>,
    game_files: Option<GameFiles>,
    thumbnail_dates: HashMap<PathBuf, Option<SystemTime>>,
}

impl Worker {
    fn run(mut self, rx: Receiver<Command>) {
        let picked = self.config.tf2_dir.as_deref().filter(|d| steam::is_tf2_dir(d)).and_then(steam::resolve_tf2_dir);
        if let Some(dir) = picked.or_else(steam::find_tf2) {
            self.open(dir);
        }
        self.state.ready = true;
        loop {
            self.refresh();
            match rx.recv_timeout(Duration::from_millis(1500)) {
                Ok(command) => self.handle(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn publish(&self) {
        let mut shared = self.shared.lock().unwrap();
        if *shared != self.state {
            *shared = self.state.clone();
            drop(shared);
            (self.repaint)();
        }
    }

    fn refresh(&mut self) {
        if let Some(dir) = self.state.tf2.clone() {
            self.state.running = (self.is_running)(&dir);
            if !self.state.running
                && let Some(target) = self.state.pending.take()
            {
                self.switch_now(target);
            }
        }
        if let Some(library) = &self.library {
            self.state.huds = library.scan(&self.config);
        }
        self.refresh_sprays();
        self.state.conflict = self.waiting.front().map(|s| s.folder.clone());
        self.publish();
    }

    fn refresh_sprays(&mut self) {
        let Some(tf2) = &self.state.tf2 else { return };
        self.state.sprays = spray::list(tf2);
        let sprays = &self.state.sprays;
        let dates = &mut self.thumbnail_dates;
        dates.retain(|path, date| sprays.iter().any(|s| s.path == *path && s.modified == *date));
        self.state.thumbnails.retain(|path, _| dates.contains_key(path));
        // A few at a time, so a big collection doesn't hold up other work.
        for s in sprays.iter().filter(|s| !self.thumbnail_dates.contains_key(&s.path)).take(12).collect::<Vec<_>>() {
            self.thumbnail_dates.insert(s.path.clone(), s.modified);
            if let Some(image) = spray::thumbnail(&s.path) {
                self.state.thumbnails.insert(s.path.clone(), Shared::new(image));
            }
        }
    }

    fn say(&mut self, text: impl Into<String>) {
        self.state.message = Some(Message { text: text.into(), is_error: false });
    }

    fn complain(&mut self, text: impl Into<String>) {
        self.state.message = Some(Message { text: text.into(), is_error: true });
    }

    fn open(&mut self, dir: PathBuf) {
        let library = Library::new(&dir);
        match library.prepare() {
            Ok(()) => {
                self.library = Some(library);
                let fixed = spray::repair_all(&dir);
                if fixed > 0 {
                    self.say(format!("Fixed {fixed} of your sprays. Pick one again in TF2's options."));
                }
                self.state.tf2 = Some(dir);
            }
            Err(e) => self.complain(format!("Can't write to {}: {e}", dir.display())),
        }
    }

    fn save_config(&mut self) {
        if let Err(e) = self.config.save() {
            self.complain(format!("Couldn't save settings: {e}"));
        }
    }

    fn name_of(&self, path: &Path) -> String {
        let hud = self.state.huds.iter().find(|h| h.path == path);
        hud.map_or_else(|| "HUD".into(), |h| h.name.clone())
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Add(paths) => self.add(paths),
            Command::Resolve(answer) => self.resolve(answer),
            Command::Switch(target) => {
                if self.state.tf2.clone().is_some_and(|d| (self.is_running)(&d)) {
                    self.state.pending = Some(target);
                    self.state.message = None;
                } else {
                    self.switch_now(target);
                }
            }
            Command::CancelPending => self.state.pending = None,
            Command::Rename(path, name) => self.rename(&path, name.trim()),
            Command::Remove(path) => self.remove(&path),
            Command::NotAHud(path) => {
                let name = self.name_of(&path);
                if let Some(folder) = path.file_name() {
                    let k = key(&folder.to_string_lossy());
                    self.config.managed.remove(&k);
                    self.config.ignored.insert(k);
                    self.say(format!("{name} will be left alone from now on."));
                    self.save_config();
                }
            }
            Command::SetTf2Dir(picked) => match steam::resolve_tf2_dir(&picked) {
                Some(dir) => {
                    self.waiting.clear();
                    self.state.pending = None;
                    self.state.message = None;
                    self.state.items.clear();
                    self.game_files = None;
                    self.open(dir.clone());
                    self.config.tf2_dir = Some(dir);
                    self.save_config();
                }
                None => self.complain("TF2 isn't in that folder. Pick the one called Team Fortress 2."),
            },
            Command::AddSprays(paths, fit) => self.add_sprays(paths, fit),
            Command::RemoveSpray(path) => {
                let Some(tf2) = &self.state.tf2 else { return };
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                match spray::remove(tf2, &path) {
                    Ok(()) => self.say(format!("Moved {name} to the Recycle Bin.")),
                    Err(e) => self.complain(e),
                }
            }
            Command::LoadPictures(paths) => self.load_pictures(paths),
            Command::LoadItem(item) => self.load_item(item),
            Command::LoadWorn(item, class) => self.load_worn(item, class),
            Command::SavePicture { to, picture, item } => match picture.save_with_format(&to, image::ImageFormat::Png) {
                Ok(()) => {
                    let file = to.file_name().unwrap_or_default().to_string_lossy();
                    let done = format!("Saved {file}. In TF2, use a Decal Tool on your {} and pick that file.", item.name());
                    // A full color picture left in place would be laid over
                    // the recolored one.
                    match self.state.tf2.as_deref().map_or(Ok(false), |tf2| decal::remove_layer(tf2, item)) {
                        Ok(true) => self.say(format!("{done} Your earlier full color picture was moved to the Recycle Bin.")),
                        Ok(false) => self.say(done),
                        Err(e) => self.complain(format!("{done} {e}")),
                    }
                    self.state.pictures = None;
                }
                Err(e) => self.complain(format!("Couldn't save the picture: {e}")),
            },
            Command::SetLayer(item, picture) => self.set_layer(item, &picture),
            Command::DismissTutorial => self.state.tutorial = None,
            Command::FindLayers => self.find_layers(),
            Command::ClearLayers(files) => self.clear_layers(&files),
            Command::KeepLayers => self.state.layers = None,
            Command::ForgetPictures => self.state.pictures = None,
            Command::Say(message) => self.state.message = Some(message),
            Command::ClearMessage => self.state.message = None,
        }
    }

    fn set_layer(&mut self, item: Item, picture: &RgbaImage) {
        let Some(tf2) = self.state.tf2.clone() else {
            return self.complain("Choose your TF2 folder first.");
        };
        match decal::install_layer(&tf2, item, picture) {
            Ok(layer) => {
                self.state.pictures = None;
                self.state.message = None;
                self.state.tutorial =
                    Some(Tutorial { item, pick: layer.pick, folder: layer.folder, beaten_by: layer.beaten_by });
            }
            Err(e) => self.complain(e),
        }
    }

    fn find_layers(&mut self) {
        let Some(tf2) = self.state.tf2.clone() else { return };
        let found = decal::find_layers(&tf2);
        if found.is_empty() {
            self.say("There are no decal pictures in TF2's folders.");
        } else {
            self.state.layers = Some(found);
        }
    }

    fn clear_layers(&mut self, files: &[PathBuf]) {
        self.state.layers = None;
        let Some(tf2) = self.state.tf2.clone() else { return };
        match decal::clear_layers(&tf2, files) {
            Ok(1) => self.say("Moved 1 decal picture to the Recycle Bin."),
            Ok(n) => self.say(format!("Moved {n} decal pictures to the Recycle Bin.")),
            Err(e) => self.complain(e),
        }
    }

    fn switch_now(&mut self, target: Target) {
        let Some(library) = &self.library else { return };
        let name = match &target {
            Some(path) => self.name_of(path),
            None => "the default TF2 HUD".into(),
        };
        match library.switch(target.as_deref(), &mut self.config) {
            Ok(()) => {
                self.say(format!("Switched to {name}."));
                self.save_config();
            }
            Err(e) => self.complain(e),
        }
    }

    fn add(&mut self, paths: Vec<PathBuf>) {
        if self.library.is_none() {
            return self.complain("Choose your TF2 folder first, then add HUDs.");
        }
        let mut added = Vec::new();
        let mut errors = Vec::new();
        for path in paths {
            let label = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            self.state.busy = Some(format!("Adding {label}"));
            self.publish();
            let Some(library) = &self.library else { return };
            match library.stage(&path) {
                Err(e) => errors.push(format!("{label}: {e}")),
                Ok(staged) => {
                    for hud in staged {
                        let queued = self.waiting.iter().any(|w| key(&w.folder) == key(&hud.folder));
                        if queued || library.conflicts(&hud) {
                            self.waiting.push_back(hud);
                            continue;
                        }
                        match library.add(&hud, OnConflict::KeepBoth) {
                            Ok(folder) => added.push(folder),
                            Err(e) => errors.push(e),
                        }
                    }
                }
            }
        }
        self.state.busy = None;
        for folder in &added {
            self.config.ignored.remove(&key(folder));
        }
        let mut text = String::new();
        if !added.is_empty() {
            text = format!("Added {}.", added.join(", "));
        }
        if let Some(first) = errors.first() {
            text = format!("{text} {first}").trim().to_string();
            if errors.len() > 1 {
                text += &format!(" ({} more couldn't be added.)", errors.len() - 1);
            }
            self.complain(text);
        } else if !text.is_empty() {
            self.say(text);
        }
    }

    fn add_sprays(&mut self, paths: Vec<PathBuf>, fit: Fit) {
        let Some(tf2) = self.state.tf2.clone() else { return };
        let mut added = Vec::new();
        let mut errors = Vec::new();
        for path in paths {
            let label = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            self.state.busy = Some(format!("Making a spray from {label}"));
            self.publish();
            match spray::add(&tf2, &path, fit) {
                Ok(name) => added.push(name),
                Err(e) => errors.push(format!("{label}: {e}")),
            }
        }
        self.state.busy = None;
        let done = if added.is_empty() {
            String::new()
        } else {
            format!("Added {}. In TF2, pick it under Options, Multiplayer.", added.join(", "))
        };
        match errors.first() {
            Some(e) => self.complain(format!("{done} {e}").trim().to_string()),
            None => self.say(done),
        }
    }

    fn load_pictures(&mut self, paths: Vec<PathBuf>) {
        let mut pictures = Vec::new();
        for path in paths.iter().take(4) {
            match picture::load(path, 1) {
                // Far more than TF2 uses, but no need to keep a huge photo around.
                Ok(mut frames) => {
                    let image = frames.remove(0).image;
                    let long = image.width().max(image.height());
                    pictures.push(if long > 1024 {
                        let shrink = |v: u32| (v as u64 * 1024 / long as u64).max(1) as u32;
                        picture::resize(&image, shrink(image.width()), shrink(image.height()))
                    } else {
                        image
                    });
                }
                Err(e) => {
                    let label = path.file_name().unwrap_or_default().to_string_lossy();
                    return self.complain(format!("{label}: {e}"));
                }
            }
        }
        if !pictures.is_empty() {
            self.state.message = None;
            self.state.pictures = Some(Shared::new(pictures));
        }
    }

    fn load_item(&mut self, item: Item) {
        let Some(tf2) = self.state.tf2.clone() else { return };
        let files = self.game_files.get_or_insert_with(|| GameFiles::open(&tf2));
        let known = self.state.items.get(&item).and_then(|i| i.0.model.clone());
        let model = known.or_else(|| Model::load(files, item.model()).map(Arc::new));
        // Read again each time, since a mod can add or change it.
        let overlay = decal::overlay(&tf2, files, item);
        self.state.items.insert(item, Shared::new(ItemFiles { model, overlay, shown: [0; 4] }));
    }

    fn load_worn(&mut self, item: Item, class: Class) {
        let Some(tf2) = self.state.tf2.clone() else { return };
        let files = self.game_files.get_or_insert_with(|| GameFiles::open(&tf2));
        let loaded = if item == Item::Flair {
            Model::load_flair(files, class)
        } else {
            Model::load_pinned(files, item.model(), class).map(|m| (m, [0; 4]))
        };
        let (model, shown) = loaded.map_or((None, [0; 4]), |(m, shown)| (Some(Arc::new(m)), shown));
        let overlay = decal::overlay(&tf2, files, item);
        // Only the one being looked at is kept: a class's body and its
        // textures take a fair bit of memory, and loading one is quick.
        self.state.worn = Some(((item, class), Shared::new(ItemFiles { model, overlay, shown })));
    }

    fn resolve(&mut self, answer: Option<OnConflict>) {
        let (Some(hud), Some(library)) = (self.waiting.pop_front(), &self.library) else { return };
        let Some(how) = answer else { return };
        match library.add(&hud, how) {
            Ok(folder) if how == OnConflict::Replace => self.say(format!("Replaced {folder}. The old copy is in the Recycle Bin.")),
            Ok(folder) => self.say(format!("Added {folder}.")),
            Err(e) => self.complain(e),
        }
    }

    fn rename(&mut self, path: &Path, name: &str) {
        let Some(folder) = path.file_name().map(|f| f.to_string_lossy().into_owned()) else { return };
        if name.is_empty() || name == folder {
            self.config.names.remove(&key(&folder));
        } else {
            self.config.names.insert(key(&folder), name.to_string());
        }
        self.save_config();
    }

    fn remove(&mut self, path: &Path) {
        let Some(library) = &self.library else { return };
        let name = self.name_of(path);
        match library.remove(path) {
            Ok(()) => {
                if let Some(folder) = path.file_name() {
                    let k = key(&folder.to_string_lossy());
                    self.config.names.remove(&k);
                    self.config.managed.remove(&k);
                }
                if self.state.pending == Some(Some(path.to_path_buf())) {
                    self.state.pending = None;
                }
                self.say(format!("Moved {name} to the Recycle Bin."));
                self.save_config();
            }
            Err(e) => self.complain(e),
        }
    }
}
