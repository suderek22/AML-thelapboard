mod api;

use api::{Api, Car, Record};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

const REFRESH_INTERVAL: Duration = Duration::from_secs(15);
type Catalog = BTreeMap<u32, Car>;

struct Board {
    catalog: Catalog,
    records: Vec<Record>,
}

struct Details {
    records: Vec<Record>,
    thumbnail: Result<Option<String>, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    Board(bool),
    Car(bool, u32),
}

enum Completion {
    Board(Result<Board, String>),
    Car(Result<Details, String>),
}

#[derive(Default)]
struct State {
    stock: bool,
    query: String,
    selected: Option<u32>,
    catalog: Catalog,
    boards: BTreeMap<bool, Result<Vec<Record>, String>>,
    details: BTreeMap<(bool, u32), Result<Details, String>>,
    worker: Option<(Job, mpsc::Receiver<Completion>)>,
    refreshed: BTreeMap<bool, Instant>,
}

impl State {
    fn poll(&mut self) {
        let Some((job, receiver)) = &self.worker else {
            return;
        };
        let job = *job;
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => match job {
                Job::Board(_) => {
                    Completion::Board(Err("Leaderboard worker stopped unexpectedly".into()))
                }
                Job::Car(_, _) => {
                    Completion::Car(Err("Car details worker stopped unexpectedly".into()))
                }
            },
        };
        self.worker = None;
        match (job, result) {
            (Job::Board(stock), Completion::Board(result)) => {
                let result = result.map(|board| {
                    self.catalog = board.catalog;
                    board.records
                });
                self.boards.insert(stock, result);
            }
            (Job::Car(stock, id), Completion::Car(result)) => {
                self.details.insert((stock, id), result);
            }
            _ => unreachable!("Worker completion must match its job"),
        }
    }

    fn start(&mut self, job: Job) -> Result<(), String> {
        if self.worker.is_some() {
            return Ok(());
        }
        pin_module()?;
        let catalog = self.catalog.clone();
        let car = match job {
            Job::Car(_, id) => catalog.get(&id).cloned(),
            _ => None,
        };
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("lapboard-fetch".into())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| match job {
                    Job::Board(stock) => Completion::Board((|| {
                        let api = Api::new(api::ORIGIN)?;
                        let catalog = if catalog.is_empty() {
                            api.catalog()?
                        } else {
                            catalog
                        };
                        Ok(Board {
                            catalog,
                            records: api::best_cars(api.records(stock, None)?),
                        })
                    })()),
                    Job::Car(stock, id) => Completion::Car((|| {
                        let api = Api::new(api::ORIGIN)?;
                        let records = api::best_players(api.records(stock, Some(id))?);
                        let thumbnail = match car {
                            Some(car) => api.thumbnail(&car),
                            None => Ok(None),
                        };
                        Ok(Details { records, thumbnail })
                    })()),
                }))
                .unwrap_or_else(|_| match job {
                    Job::Board(_) => Completion::Board(Err("Leaderboard worker panicked".into())),
                    Job::Car(_, _) => Completion::Car(Err("Car details worker panicked".into())),
                });
                // The receiver is owned by the UI state; dropping it means the result is no longer needed.
                let _ = sender.send(result);
            })
            .map_err(|error| format!("Could not start leaderboard worker: {error}"))?;
        if let Job::Board(stock) = job {
            self.refreshed.insert(stock, Instant::now());
        }
        self.worker = Some((job, receiver));
        Ok(())
    }

    fn visible(&self) -> Vec<(usize, &Record)> {
        let needle = self.query.trim().to_lowercase();
        match self.boards.get(&self.stock) {
            Some(Ok(records)) => records
                .iter()
                .enumerate()
                .filter(|(_, record)| {
                    self.car_name(record.header.car_id)
                        .to_lowercase()
                        .contains(&needle)
                })
                .map(|(index, record)| (index + 1, record))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn car_name(&self, id: u32) -> String {
        self.catalog
            .get(&id)
            .map(Car::label)
            .unwrap_or_else(|| format!("Unknown car (ID {id})"))
    }

    fn render(&mut self) -> Result<Value, String> {
        self.poll();
        if !self.boards.contains_key(&self.stock) {
            self.start(Job::Board(self.stock))?;
        }
        let visible = self.visible();
        if !visible
            .iter()
            .any(|(_, record)| Some(record.header.car_id) == self.selected)
        {
            self.selected = visible.first().map(|(_, record)| record.header.car_id);
        }
        let rows: Vec<_> = self.visible().iter().map(|(place, record)| json!({
            "id": record.header.car_id.to_string(),
            "cells": [place.to_string(), self.car_name(record.header.car_id), api::time(record.lap.time_ms)]
        })).collect();
        if let Some(id) = self.selected
            && !self.details.contains_key(&(self.stock, id))
        {
            self.start(Job::Car(self.stock, id))?;
        }
        let mut left = vec![
            json!({"type":"table", "id":"cars", "columns": columns("Car name"),
            "rows": rows, "selected": self.selected.map(|id| id.to_string())}),
        ];
        match self.boards.get(&self.stock) {
            Some(Err(error)) => left.insert(0, label(error)),
            Some(Ok(records)) if records.is_empty() => {
                left.insert(0, label("No laps have been submitted for this board."))
            }
            Some(Ok(_)) if rows.is_empty() => left.insert(0, label("No cars match your search.")),
            None => left.insert(0, label("Loading Power Lap Times...")),
            _ => {}
        }
        let mut right = Vec::new();
        if let Some(id) = self.selected {
            match self.details.get(&(self.stock, id)) {
                Some(Ok(details)) => {
                    match &details.thumbnail {
                        Ok(Some(data)) => right.push(json!({"type":"image", "id":"car-thumbnail",
                            "data":data, "alt":self.car_name(id)})),
                        Ok(None) => right.push(label("No thumbnail is available for this car.")),
                        Err(error) => right.push(label(&format!("Thumbnail unavailable: {error}"))),
                    }
                    right.push(json!({"type":"heading","text":self.car_name(id)}));
                    right.push(label("Personal bests, fastest first"));
                    let player_rows: Vec<_> = details.records.iter().enumerate().map(|(index, record)| json!({
                        "id": index.to_string(), "cells":[(index+1).to_string(), record.header.player_name, api::time(record.lap.time_ms)]
                    })).collect();
                    if player_rows.is_empty() {
                        right.push(label("No player times are available for this car."));
                    } else {
                        right.push(json!({"type":"table","id":"players","columns":columns("Player"),"rows":player_rows}));
                    }
                }
                Some(Err(error)) => {
                    right.push(json!({"type":"heading","text":self.car_name(id)}));
                    right.push(label(error));
                    right.push(
                        json!({"type":"button","id":"retry-car","label":"Retry car details"}),
                    );
                }
                None => {
                    right.push(json!({"type":"heading","text":self.car_name(id)}));
                    right.push(label("Loading player times and thumbnail..."));
                }
            }
        } else {
            right.push(label("Select a car to see its thumbnail and player times."));
        }
        let mut response = json!({"widgets":[
            {"type":"heading","text":"Power Lap Times - Dunsfold Aerodrome"},
            {"type":"markdown","text":"Live results from [thelapboard.com](https://thelapboard.com/)."},
            {"type":"button","id":"refresh","label":"Refresh leaderboard"},
            {"type":"checkbox","id":"stock","label":"Stock cars only","value":self.stock},
            {"type":"text_input","id":"search","label":"Search cars","value":self.query},
            {"type":"label","text":format!("{} cars shown | {}", rows.len(), if self.stock { "Stock board" } else { "All cars board" })},
            {"type":"columns","id":"leaderboard","left":left,"right":right}
        ]});
        if self.worker.is_some() {
            response["repaint_after_ms"] = json!(250);
        }
        if response.to_string().len() > 1024 * 1024 {
            return Err("Leaderboard is too large for the plugin interface".into());
        }
        Ok(response)
    }

    fn event(&mut self, request: &Value) -> Result<Value, String> {
        self.poll();
        match request["id"].as_str().ok_or("Missing event ID")? {
            "stock" => {
                self.stock = request["value"]
                    .as_bool()
                    .ok_or("Stock filter must be a boolean")?;
                self.selected = None;
            }
            "search" => {
                let query = request["value"].as_str().ok_or("Search must be text")?;
                if query.len() > 256 {
                    return Err("Search is too long".into());
                }
                self.query = query.to_owned();
            }
            "cars" => {
                let id: u32 = request["value"]
                    .as_str()
                    .ok_or("Missing car selection")?
                    .parse()
                    .map_err(|_| "Invalid car selection")?;
                if !self
                    .visible()
                    .iter()
                    .any(|(_, record)| record.header.car_id == id)
                {
                    return Err("The selected car is not on this leaderboard".into());
                }
                self.selected = Some(id);
            }
            "players" => {}
            "refresh" => {
                if self.worker.is_some() {
                    return Ok(json!({"status":"A Lapboard request is already in progress."}));
                }
                if self
                    .refreshed
                    .get(&self.stock)
                    .is_some_and(|last| last.elapsed() < REFRESH_INTERVAL)
                {
                    return Ok(
                        json!({"status":"Please wait 15 seconds between leaderboard refreshes."}),
                    );
                }
                self.boards.remove(&self.stock);
                self.details.retain(|(stock, _), _| *stock != self.stock);
                self.catalog.clear();
                self.start(Job::Board(self.stock))?;
            }
            "retry-car" => {
                if self.worker.is_some() {
                    return Ok(json!({"status":"A Lapboard request is already in progress."}));
                }
                let id = self.selected.ok_or("Select a car first")?;
                self.details.remove(&(self.stock, id));
                self.start(Job::Car(self.stock, id))?;
            }
            _ => return Err("Unknown Lapboard event".into()),
        }
        Ok(json!({}))
    }
}

fn columns(name: &str) -> Value {
    json!([{"id":"place","label":"Place"},{"id":"name","label":name},{"id":"time","label":"Time"}])
}

fn label(text: &str) -> Value {
    json!({"type":"label","text":text})
}

fn handler(request: &Value) -> Result<Value, String> {
    if request["method"] == "contributions" {
        return Ok(json!({"tabs":[{"id":"lapboard","label":"The Lapboard"}]}));
    }
    if request["surface"] != "tab" || request["panel"] != "lapboard" {
        return Err("Unsupported Lapboard panel".into());
    }
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    let mut state = STATE
        .get_or_init(|| Mutex::new(State::default()))
        .lock()
        .map_err(|_| "Lapboard state is unavailable")?;
    match request["method"].as_str() {
        Some("render") => state.render(),
        Some("event") => state.event(request),
        _ => Err("Unsupported Lapboard request".into()),
    }
}

#[cfg(windows)]
fn pin_module() -> Result<(), String> {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    if unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            pin_module as *const () as *const u16,
            &mut module,
        )
    } == 0
    {
        return Err(format!(
            "Could not keep the plugin loaded during requests: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn pin_module() -> Result<(), String> {
    Err("The Lapboard plugin requires Windows".into())
}

#[repr(C)]
pub struct Descriptor {
    pub size: u32,
    pub abi_version: u32,
    pub id: *const c_char,
    pub name: *const c_char,
    pub author: *const c_char,
    pub version: *const c_char,
    pub repository: *const c_char,
    pub description: *const c_char,
    pub invoke: extern "C" fn(*const c_char) -> *const c_char,
}

// Descriptor strings are immutable static C strings.
unsafe impl Sync for Descriptor {}

thread_local! {
    static RESPONSE: RefCell<CString> = RefCell::new(CString::default());
}

extern "C" fn invoke(request: *const c_char) -> *const c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if request.is_null() {
            return Err("Missing plugin request".into());
        }
        let bytes = unsafe { CStr::from_ptr(request) }.to_bytes();
        if bytes.len() > 1024 * 1024 {
            return Err("Plugin request is too large".into());
        }
        let request = serde_json::from_slice(bytes)
            .map_err(|error| format!("Invalid plugin request: {error}"))?;
        handler(&request)
    }))
    .unwrap_or_else(|_| Err("The Lapboard plugin encountered an unexpected error".into()))
    .unwrap_or_else(|error: String| json!({"error":error}));
    RESPONSE.with(|buffer| {
        let mut buffer = buffer.borrow_mut();
        *buffer = CString::new(result.to_string()).expect("JSON escapes NUL characters");
        buffer.as_ptr()
    })
}

static DESCRIPTOR: Descriptor = Descriptor {
    size: std::mem::size_of::<Descriptor>() as u32,
    abi_version: 1,
    id: c"thelapboard".as_ptr(),
    name: c"The Lapboard".as_ptr(),
    author: c"suderek22".as_ptr(),
    version: concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast(),
    repository: c"suderek22/AML-thelapboard".as_ptr(),
    description: c"Live Power Lap Times, stock-car filtering and player records. Requires Anthem Mod Manager 0.7.4 or newer.".as_ptr(),
    invoke,
};

#[unsafe(no_mangle)]
pub extern "C" fn anthem_plugin_v1() -> *const Descriptor {
    &DESCRIPTOR
}

#[cfg(test)]
mod tests;
