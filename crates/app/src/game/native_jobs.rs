//! Native loading (#557). One worker owns each job from start to finish.
//! Its futures (including individual file reads) never cross threads.
//! Only the owned inputs and results travel. The window, GPU, mixer and
//! network link all stay with the event loop.

use std::rc::Rc;
use std::sync::{Arc, Weak, mpsc};

use glasnost_audio::bank::SoundBank;
#[cfg(test)]
use glasnost_audio::music::Music;
use glasnost_audio::music::{Load, TrackSource};
use glasnost_audio::music_files::{InstallMusic, VfsTracks, serve_loading_track};
use glasnost_vfs::{PickedFile, SharedVfs, Vfs};

use super::client::{Client, Done, Job, run_job};
use super::install::Install;

/// The loading screen starts its track before the window dispatches the
/// match job (S-0703 claim 11). Read it independently so neither a slow
/// track nor a slow map prevents the other from starting. The game gets
/// its own player, so a late read cannot interrupt in-game music.
#[cfg(test)]
pub(super) fn loading_player(music: &InstallMusic) -> Music {
    music.player_with(loading_source(&music.files))
}

/// The background [`TrackSource`] used by [`loading_player`].
pub(super) fn loading_source(files: &VfsTracks) -> Box<dyn TrackSource> {
    Box::new(LoadingTrack {
        files: files.clone(),
        pending: None,
    })
}

struct LoadingTrack {
    files: VfsTracks,
    pending: Option<mpsc::Receiver<Load>>,
}

impl TrackSource for LoadingTrack {
    fn open(&mut self, k: usize) -> Load {
        self.pending = None;
        let Some(file) = self.files.location(k) else {
            return Load::Failed;
        };
        let (Some(source), Ok(len)) = (file.source.shared(), usize::try_from(file.len)) else {
            return Load::Failed;
        };
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("loading-track".into())
            .spawn(move || {
                pollster::block_on(serve_loading_track(&source, file.offset, len, |load| {
                    let _ = tx.send(load);
                }));
            });
        if thread.is_err() {
            return Load::Failed;
        }
        self.pending = Some(rx);
        Load::Pending
    }

    fn poll(&mut self) -> Load {
        let Some(rx) = &self.pending else {
            return Load::Pending;
        };
        let load = match rx.try_recv() {
            Ok(load) => load,
            Err(mpsc::TryRecvError::Empty) => return Load::Pending,
            Err(mpsc::TryRecvError::Disconnected) => Load::Failed,
        };
        self.pending = None;
        load
    }
}

/// Rebuild local handles at the destination, never send an Rc or a future.
type Work = Box<dyn FnOnce() -> Job + Send>;
type ResultOnMain = Box<dyn FnOnce() -> Done + Send>;

const LOCAL: &str = "The install has a file that cannot be read on the loader.";

fn work(job: Job) -> Result<Work, Box<Done>> {
    Ok(match job {
        Job::Folder(dir) => Box::new(move || Job::Folder(dir)),
        Job::Mount(files) => {
            let files = files
                .into_iter()
                .map(|f| Some((f.path, f.source.shared()?)))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| Box::new(Done::Mounted(Err(LOCAL.into()))))?;
            Box::new(move || {
                Job::Mount(
                    files
                        .into_iter()
                        .map(|(path, source)| PickedFile {
                            path,
                            source: Rc::new(source),
                        })
                        .collect(),
                )
            })
        }
        Job::Prepare(vfs, rule_files) => {
            let vfs = vfs
                .into_shared()
                .map_err(|vfs| Box::new(Done::Prepared(*vfs, Err(LOCAL.into()))))?;
            Box::new(move || Job::Prepare(vfs.into_local(), rule_files))
        }
        Job::Match(vfs, job) => {
            let mount = match vfs.map(Vfs::into_shared).transpose() {
                Ok(shared) => shared,
                Err(_) => return Err(Box::new(Done::Match(job.failed(LOCAL.into())))),
            };
            Box::new(move || Job::Match(mount.map(SharedVfs::into_local), job))
        }
        Job::Import(request) => Box::new(move || Job::Import(request)),
        Job::FetchCatalog {
            id,
            url,
            fetcher,
            ticket,
            lifetime,
        } => Box::new(move || Job::FetchCatalog {
            id,
            url,
            fetcher,
            ticket,
            lifetime,
        }),
        Job::FetchRemoteMod {
            id,
            request,
            fetcher,
            ticket,
            lifetime,
        } => Box::new(move || Job::FetchRemoteMod {
            id,
            request,
            fetcher,
            ticket,
            lifetime,
        }),
        Job::Mod {
            choice,
            vfs,
            pack,
            cosmetic_only_required,
            ticket,
            lifetime,
        } => {
            let vfs = vfs.into_shared().map_err(|vfs| {
                Box::new(Done::Mod {
                    ticket: ticket.clone(),
                    vfs: *vfs,
                    package: None,
                    menu: Err(LOCAL.into()),
                })
            })?;
            Box::new(move || Job::Mod {
                vfs: vfs.into_local(),
                choice,
                pack,
                cosmetic_only_required,
                ticket,
                lifetime,
            })
        }
        Job::Generate { request, vfs } => {
            let mount = match vfs.map(|v| v.into_shared()).transpose() {
                Ok(shared) => shared,
                Err(_) => return Err(Box::new(Done::Generated(request.failed(LOCAL.into())))),
            };
            Box::new(move || Job::Generate {
                request,
                vfs: mount.map(|v| v.into_local()),
            })
        }
        Job::Start {
            vfs,
            rule_files,
            package_art,
            presentation,
            file,
            lobby,
            offered,
            seed,
            speech,
            local,
            cursor,
            palettes,
            colour_blind,
            xbrz_upscale,
            watch,
        } => {
            let vfs = vfs.into_shared().map_err(|vfs| {
                Box::new(Done::Started(
                    *vfs,
                    Box::new(Err(LOCAL.into())),
                    SoundBank::new(),
                ))
            })?;
            Box::new(move || Job::Start {
                vfs: vfs.into_local(),
                rule_files,
                package_art,
                presentation,
                file,
                lobby,
                offered,
                seed,
                speech,
                local,
                cursor,
                palettes,
                colour_blind,
                xbrz_upscale,
                watch,
            })
        }
    })
}

// All incoming sources were shared above or opened by native_files.
// Mounting game archives only adds locations within those sources.
fn share(vfs: Vfs) -> SharedVfs {
    vfs.into_shared()
        .unwrap_or_else(|_| panic!("native source lost its shared handle"))
}

type Menu = Result<Box<Install>, String>;

// Both kinds of menu preparation rebuild the local music handles on the
// main thread, against the same snapshot used for the rest of the menu.
fn prepared(
    vfs: Vfs,
    menu: Menu,
    finish: impl FnOnce(Vfs, Menu) -> Done + Send + 'static,
) -> ResultOnMain {
    let vfs = share(vfs);
    let menu = menu.map(|i| i.map_music(|m| (m.db, m.settings, m.warnings)));
    Box::new(move || {
        let vfs = vfs.into_local();
        let menu = menu.map(|i| {
            Box::new(i.map_music(|(db, settings, warnings)| InstallMusic {
                files: VfsTracks::find(&vfs, &db),
                db,
                settings,
                warnings,
            }))
        });
        finish(vfs, menu)
    })
}

fn result(done: Done) -> ResultOnMain {
    match done {
        Done::Mounted(r) => {
            let r = r.map(share);
            Box::new(move || Done::Mounted(r.map(|v| v.into_local())))
        }
        Done::Prepared(vfs, r) => prepared(vfs, r, Done::Prepared),
        Done::Mod {
            vfs,
            ticket,
            package,
            menu,
        } => prepared(vfs, menu, move |vfs, menu| Done::Mod {
            vfs,
            ticket,
            package,
            menu,
        }),
        Done::Match(reply) => Box::new(move || Done::Match(reply)),
        Done::Imported(reply) => Box::new(move || Done::Imported(reply)),
        Done::CatalogFetched { ticket, result } => {
            Box::new(move || Done::CatalogFetched { ticket, result })
        }
        Done::RemoteModFetched { ticket, result } => {
            Box::new(move || Done::RemoteModFetched { ticket, result })
        }
        Done::Generated(reply) => Box::new(move || Done::Generated(reply)),
        Done::Started(vfs, session, voices) => {
            let vfs = share(vfs);
            Box::new(move || Done::Started(vfs.into_local(), session, voices))
        }
    }
}

struct Request {
    ticket: Weak<()>,
    work: Work,
}

pub(super) struct Finished {
    ticket: Weak<()>,
    done: Option<ResultOnMain>,
}

pub(super) struct Loader {
    tx: mpsc::Sender<Request>,
    /// Superseding a request or dropping the window invalidates its ticket.
    /// No worker waits on the event loop, and shutdown never joins an I/O.
    active: Option<Arc<()>>,
}

impl Loader {
    pub(super) fn new(deliver: impl Fn(Finished) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel::<Request>();
        let thread = std::thread::Builder::new()
            .name("game-loader".into())
            // The import and map builders have large stack frames in debug.
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                for Request { ticket, work } in rx {
                    if ticket.upgrade().is_none() {
                        continue;
                    }
                    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        result(pollster::block_on(run_job(work())))
                    }))
                    .ok();
                    if ticket.upgrade().is_some() {
                        deliver(Finished { ticket, done });
                    }
                }
            });
        if thread.is_err() {
            // Dropping the receiver makes dispatch report the failed start.
            log::warn!("could not start the game loader");
        }
        Self { tx, active: None }
    }

    pub(super) fn dispatch(&mut self, client: &mut Client) {
        let Some(job) = client.job.take() else { return };
        self.active = None;
        let work = match work(job) {
            Ok(work) => work,
            Err(d) => return client.done(*d),
        };
        let ticket = Arc::new(());
        let request = Request {
            ticket: Arc::downgrade(&ticket),
            work,
        };
        self.active = Some(ticket);
        if let Err(e) = self.tx.send(request) {
            self.active = None;
            let why = "The game loader could not start.".to_string();
            client.done(match (e.0.work)() {
                Job::Folder(_) | Job::Mount(_) => Done::Mounted(Err(why)),
                Job::Prepare(vfs, _) => Done::Prepared(vfs, Err(why)),
                Job::Mod { vfs, ticket, .. } => Done::Mod {
                    vfs,
                    ticket,
                    package: None,
                    menu: Err(why),
                },
                Job::Match(_, job) => Done::Match(job.failed(why)),
                Job::Import(request) => Done::Imported(request.failed(why)),
                Job::FetchCatalog { ticket, .. } => Done::CatalogFetched {
                    ticket,
                    result: Err(super::mod_fetch::FetchError::Other(why)),
                },
                Job::FetchRemoteMod { ticket, .. } => Done::RemoteModFetched {
                    ticket,
                    result: Err(super::client::RemoteModError::Fetch(
                        super::mod_fetch::FetchError::Other(why),
                    )),
                },
                Job::Generate { request, .. } => Done::Generated(request.failed(why)),
                Job::Start { vfs, .. } => Done::Started(vfs, Box::new(Err(why)), SoundBank::new()),
            });
        }
    }

    pub(super) fn finish(&mut self, client: &mut Client, f: Finished) {
        if f.ticket.upgrade().is_none() || client.job.is_some() {
            return;
        }
        self.active = None;
        match f.done {
            Some(done) => client.done(done()),
            None => client.loader_failed(),
        }
    }
}

#[cfg(test)]
#[path = "native_jobs_tests.rs"]
pub(super) mod tests;
