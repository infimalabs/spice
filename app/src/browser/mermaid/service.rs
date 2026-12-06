//! Page-local singleton scheduling over a small pool of isolated renderers.
//! Cancellation drops subscribers, not running JS.
//!
//! Renderers open only while renders wait for one and close again once idle,
//! down to a single warm renderer; a page without equations or diagrams opens
//! none. A failed renderer takes only its own render with it unless it was the
//! last one, which fails everything still waiting.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::rc::{Rc, Weak};

use gloo_timers::callback::Timeout;
use yew::{AttrValue, Callback};

use super::Theme;
use super::frame::{Frame, document_route};

const SOURCE_UNITS: usize = 50_000;
const WORKERS: usize = 4;
// Bytes bound the cache; the entry count only stops a flood of tiny renders.
const CACHE_ENTRIES: usize = 1024;
const CACHE_BYTES: usize = 32 * 1024 * 1024;
const COALESCE_MILLIS: u32 = 80;
const RESPONSE_MILLIS: u32 = 30_000;
const IDLE_MILLIS: u32 = 10_000;

#[derive(Clone)]
pub(super) struct Render {
    pub(super) image: AttrValue,
    pub(super) geometry: Rc<crate::mermaid_geometry::Geometry>,
}

pub(super) type Outcome = Result<Render, AttrValue>;
pub(super) type Shared = Rc<RefCell<Service>>;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub(super) kind: super::RenderKind,
    pub(super) source: AttrValue,
    pub(super) theme: Theme,
    pub(super) generation: AttrValue,
    pub(super) node_ids: Rc<Vec<String>>,
}

pub(super) struct Subscriber {
    pub(super) host: web_sys::Element,
    pub(super) revision: AttrValue,
    pub(super) callback: Callback<Outcome>,
}

pub(super) struct RenderRequest {
    pub(super) kind: super::RenderKind,
    pub(super) source: AttrValue,
    pub(super) theme: Theme,
    pub(super) node_ids: Rc<Vec<String>>,
    pub(super) host: web_sys::Element,
    pub(super) revision: AttrValue,
    pub(super) callback: Callback<Outcome>,
}

impl Subscriber {
    fn attached(&self) -> bool {
        self.host.is_connected()
            && self.host.get_attribute("data-mermaid-revision").as_deref()
                == Some(self.revision.as_str())
    }

    fn deliver(self, outcome: Outcome) {
        if self.attached() {
            self.callback.emit(outcome);
        }
    }
}

pub(super) struct Job {
    pub(super) id: u32,
    pub(super) key: Key,
    subscribers: BTreeMap<u32, Subscriber>,
    pub(super) decoding: Option<super::frame::DecodedImage>,
}

/// One isolated renderer and the render it is working on.
pub(super) struct Worker {
    pub(super) id: u32,
    pub(super) frame: Frame,
    pub(super) active: Option<Job>,
    /// Response deadline for its load or its active render.
    deadline: Option<Timeout>,
    /// Closes it after it has sat idle beside another renderer.
    idle: Option<Timeout>,
}

pub(super) struct Service {
    pub(super) generation: AttrValue,
    pub(super) channel: String,
    pub(super) workers: Vec<Worker>,
    // Pending jobs belong to mounted consumers. Their first subscriber's ID
    // orders them; the key index lets later subscribers share the same job.
    queue: BTreeMap<u32, Job>,
    queued_keys: HashMap<Key, u32>,
    cache: VecDeque<(Key, Render)>,
    cache_bytes: usize,
    serial: u32,
    opened: u32,
    dispatch: Option<Timeout>,
}

pub(super) struct Lease {
    service: Weak<RefCell<Service>>,
    id: u32,
    job: u32,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(service) = self.service.upgrade() {
            service.borrow_mut().cancel(self.job, self.id);
        }
    }
}

fn cached_bytes(key: &Key, render: &Render) -> usize {
    key.source.len()
        + key.node_ids.iter().map(String::len).sum::<usize>()
        + render.image.len()
        + render
            .geometry
            .nodes
            .iter()
            .map(|node| std::mem::size_of_val(node) + node.id.len())
            .sum::<usize>()
}

impl Service {
    pub(super) fn new(generation: wire::Digest) -> Result<Shared, String> {
        let channel = super::super::random_uuid()?.to_string();
        Ok(Rc::new(RefCell::new(Self {
            generation: generation.to_string().into(),
            channel,
            workers: Vec::new(),
            queue: BTreeMap::new(),
            queued_keys: HashMap::new(),
            cache: VecDeque::new(),
            cache_bytes: 0,
            serial: 0,
            opened: 0,
            dispatch: None,
        })))
    }

    pub(super) fn request(shared: &Shared, request: RenderRequest) -> Result<Lease, AttrValue> {
        let RenderRequest {
            kind,
            source,
            theme,
            node_ids,
            host,
            revision,
            callback,
        } = request;
        if source.encode_utf16().take(SOURCE_UNITS + 1).count() > SOURCE_UNITS {
            return Err("Render source exceeds the 50,000 UTF-16 unit limit".into());
        }
        if kind == super::RenderKind::Diagram {
            crate::mermaid_geometry::validate_ids(&node_ids).map_err(AttrValue::from)?;
        } else if !node_ids.is_empty() {
            return Err("Math rendering does not accept diagram node IDs".into());
        }
        let mut service = shared.borrow_mut();
        let id = service
            .serial
            .checked_add(1)
            .ok_or("Renderer request limit reached; reload spice")?;
        service.serial = id;
        let key = Key {
            kind,
            source,
            theme,
            generation: service.generation.clone(),
            node_ids,
        };
        let subscriber = Subscriber {
            host,
            revision,
            callback,
        };
        let lease = |job| Lease {
            service: Rc::downgrade(shared),
            id,
            job,
        };
        if let Some(index) = service.cache.iter().position(|(cached, _)| *cached == key) {
            let entry = service.cache.remove(index).expect("located cache entry");
            let render = entry.1.clone();
            service.cache.push_back(entry);
            drop(service);
            subscriber.deliver(Ok(render));
            return Ok(lease(id));
        }
        let job = service.enqueue(key, id, subscriber);
        drop(service);
        Self::schedule(shared);
        Ok(lease(job))
    }

    fn enqueue(&mut self, key: Key, id: u32, subscriber: Subscriber) -> u32 {
        if let Some(job) = self.active_jobs_mut().find(|job| job.key == key) {
            job.subscribers.insert(id, subscriber);
            return job.id;
        }
        if let Some(&job) = self.queued_keys.get(&key) {
            self.queue
                .get_mut(&job)
                .expect("indexed pending render")
                .subscribers
                .insert(id, subscriber);
            return job;
        }
        self.queued_keys.insert(key.clone(), id);
        self.queue.insert(
            id,
            Job {
                id,
                key,
                subscribers: BTreeMap::from([(id, subscriber)]),
                decoding: None,
            },
        );
        id
    }

    fn active_jobs_mut(&mut self) -> impl Iterator<Item = &mut Job> {
        self.workers
            .iter_mut()
            .filter_map(|worker| worker.active.as_mut())
    }

    /// Render `id` while a renderer works on it.
    pub(super) fn active_job(&self, id: u32) -> Option<&Job> {
        self.workers
            .iter()
            .filter_map(|worker| worker.active.as_ref())
            .find(|job| job.id == id)
    }

    pub(super) fn active_job_mut(&mut self, id: u32) -> Option<&mut Job> {
        self.active_jobs_mut().find(|job| job.id == id)
    }

    fn cancel(&mut self, job_id: u32, id: u32) {
        if let Some(job) = self.active_job_mut(job_id) {
            job.subscribers.remove(&id);
        } else if let Some(job) = self.queue.get_mut(&job_id) {
            job.subscribers.remove(&id);
            if job.subscribers.is_empty() {
                self.queued_keys.remove(&job.key);
                self.queue.remove(&job_id);
            }
        }
    }

    fn next_job(&mut self) -> Option<Job> {
        while let Some((_, job)) = self.queue.pop_first() {
            self.queued_keys.remove(&job.key);
            if Self::has_subscribers(&job) {
                return Some(job);
            }
        }
        None
    }

    fn schedule(shared: &Shared) {
        let mut service = shared.borrow_mut();
        if service.dispatch.is_some() {
            return;
        }
        // Coalesce mounts before starting; replies advance the backlog directly.
        let weak = Rc::downgrade(shared);
        service.dispatch = Some(Timeout::new(COALESCE_MILLIS, move || {
            if let Some(shared) = weak.upgrade() {
                Self::pump(&shared);
            }
        }));
    }

    /// Hand waiting renders to idle renderers, open renderers for the rest of
    /// the backlog up to [`WORKERS`], and let spare idle renderers close.
    fn pump(shared: &Shared) {
        let mut service = shared.borrow_mut();
        let this = &mut *service;
        this.dispatch = None;
        let mut unsent = Vec::new();
        while let Some(index) =
            (this.workers.iter()).position(|worker| worker.frame.ready && worker.active.is_none())
        {
            let Some(job) = this.next_job() else {
                break;
            };
            let worker = &mut this.workers[index];
            if worker.frame.send(&job, &this.channel).is_err() {
                let mut worker = this.workers.remove(index);
                worker.active = Some(job);
                unsent.push(worker);
                continue;
            }
            worker.active = Some(job);
            worker.idle = None;
            worker.deadline = Some(Self::deadline(shared, worker.id));
        }
        let mut loading = this.workers.iter().filter(|w| !w.frame.ready).count();
        let mut unopened = false;
        while this.queue.len() > loading && this.workers.len() < WORKERS {
            let Ok(frame) = Frame::open(shared, &this.generation) else {
                unopened = true;
                break;
            };
            this.opened += 1;
            let id = this.opened;
            this.workers.push(Worker {
                id,
                frame,
                active: None,
                deadline: Some(Self::deadline(shared, id)),
                idle: None,
            });
            loading += 1;
        }
        let spare = this.workers.len() > 1;
        for worker in &mut this.workers {
            if spare && worker.frame.ready && worker.active.is_none() && worker.idle.is_none() {
                worker.idle = Some(Self::idle(shared, worker.id));
            }
        }
        let empty = this.workers.is_empty();
        drop(service);
        for worker in unsent {
            Self::lost(shared, worker, "Could not send content to its renderer");
        }
        if unopened && empty {
            Self::fail(shared, "Could not load the isolated renderer");
        }
    }

    /// A response deadline for renderer `id`, not a CPU interrupt. An iframe
    /// can block this event loop; recovery runs only once the browser can
    /// execute it.
    fn deadline(shared: &Shared, id: u32) -> Timeout {
        let weak = Rc::downgrade(shared);
        Timeout::new(RESPONSE_MILLIS, move || {
            if let Some(shared) = weak.upgrade() {
                Self::retire(
                    &shared,
                    id,
                    "Renderer did not respond; retry or reload spice",
                );
            }
        })
    }

    fn idle(shared: &Shared, id: u32) -> Timeout {
        let weak = Rc::downgrade(shared);
        Timeout::new(IDLE_MILLIS, move || {
            if let Some(shared) = weak.upgrade() {
                Self::evict(&shared, id);
            }
        })
    }

    /// Close renderer `id` if it is still idle and another idle renderer
    /// remains; a busy renderer may yet stop responding.
    fn evict(shared: &Shared, id: u32) {
        let mut service = shared.borrow_mut();
        let idle = |worker: &Worker| worker.frame.ready && worker.active.is_none();
        let Some(index) =
            (service.workers.iter()).position(|worker| worker.id == id && idle(worker))
        else {
            return;
        };
        if !(service.workers.iter()).any(|worker| worker.id != id && idle(worker)) {
            return;
        }
        let worker = service.workers.remove(index);
        drop(service);
        drop(worker);
    }

    /// Drop renderer `id` after it failed, failing its render with `reason`.
    fn retire(shared: &Shared, id: u32, reason: &'static str) {
        let mut service = shared.borrow_mut();
        let Some(index) = service.workers.iter().position(|worker| worker.id == id) else {
            return;
        };
        let worker = service.workers.remove(index);
        drop(service);
        Self::lost(shared, worker, reason);
    }

    /// Fail a removed renderer's render. Losing the last renderer fails every
    /// waiting render too; otherwise the others carry on with the backlog.
    fn lost(shared: &Shared, worker: Worker, reason: &'static str) {
        shared.borrow().probe_retired();
        let error = AttrValue::from(reason);
        if let Some(job) = worker.active {
            for subscriber in job.subscribers.into_values() {
                subscriber.deliver(Err(error.clone()));
            }
        }
        if shared.borrow().workers.is_empty() {
            Self::close(shared, reason);
        } else {
            Self::pump(shared);
        }
    }

    pub(super) fn ready(shared: &Shared, id: u32) {
        let mut service = shared.borrow_mut();
        let Some(worker) = service.workers.iter_mut().find(|worker| worker.id == id) else {
            return;
        };
        if worker.frame.ready {
            return;
        }
        worker.frame.ready = true;
        worker.deadline = None;
        drop(service);
        Self::pump(shared);
    }

    pub(super) fn has_subscribers(job: &Job) -> bool {
        job.subscribers.values().any(Subscriber::attached)
    }

    pub(super) fn finish(shared: &Shared, id: u32, outcome: Outcome) {
        let mut service = shared.borrow_mut();
        let Some(worker) = (service.workers.iter_mut())
            .find(|worker| worker.active.as_ref().is_some_and(|job| job.id == id))
        else {
            return;
        };
        worker.deadline = None;
        let job = worker.active.take().expect("matched active render");
        if outcome.is_err() {
            service.probe_retired();
        }
        if Self::has_subscribers(&job)
            && let Ok(render) = &outcome
        {
            service.cache(job.key, render.clone());
        }
        drop(service);
        for subscriber in job.subscribers.into_values() {
            subscriber.deliver(outcome.clone());
        }
        Self::pump(shared);
    }

    fn cache(&mut self, key: Key, render: Render) {
        let bytes = cached_bytes(&key, &render);
        while self.cache.len() >= CACHE_ENTRIES || self.cache_bytes + bytes > CACHE_BYTES {
            let Some((old_key, old_render)) = self.cache.pop_front() else {
                return;
            };
            self.cache_bytes -= cached_bytes(&old_key, &old_render);
        }
        self.cache_bytes += bytes;
        self.cache.push_back((key, render));
    }

    /// Close a renderer failure and check whether its app generation retired.
    fn fail(shared: &Shared, reason: &'static str) {
        shared.borrow().probe_retired();
        Self::close(shared, reason);
    }

    pub(super) fn close(shared: &Shared, reason: &'static str) {
        let mut service = shared.borrow_mut();
        service.dispatch = None;
        service.cache.clear();
        service.cache_bytes = 0;
        service.queued_keys.clear();
        let workers = std::mem::take(&mut service.workers);
        let queue = std::mem::take(&mut service.queue);
        drop(service);
        let error = AttrValue::from(reason);
        let active = workers.into_iter().filter_map(|worker| worker.active);
        for job in active.chain(queue.into_values()) {
            for subscriber in job.subscribers.into_values() {
                subscriber.deliver(Err(error.clone()));
            }
        }
    }

    /// A renderer that cannot load may belong to a generation the resident no
    /// longer serves; that answer reloads the tab into the served one.
    fn probe_retired(&self) {
        wasm_bindgen_futures::spawn_local(super::super::connection::reload_if_retired(
            document_route(&self.generation),
        ));
    }
}
