use base64::Engine;
use reqwest::blocking::Client;
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

pub const ORIGIN: &str = "https://thelapboard.com";
const MAX_JSON: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize)]
pub struct Car {
    pub id: String,
    #[serde(rename = "collectionId")]
    pub collection_id: String,
    pub source_car_id: u32,
    pub manufacturer: String,
    pub name: String,
    pub thumbnail_image: String,
}

impl Car {
    pub fn label(&self) -> String {
        format!("{} {}", self.manufacturer.trim(), self.name.trim())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogPage {
    page: u32,
    total_pages: u32,
    total_items: usize,
    items: Vec<Car>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Header {
    pub car_id: u32,
    pub player_name: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lap {
    pub time_ms: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Record {
    pub header: Header,
    pub lap: Lap,
}

#[derive(Deserialize)]
struct Records {
    records: Vec<Record>,
}

pub struct Api {
    client: Client,
    origin: String,
}

impl Api {
    pub fn new(origin: &str) -> Result<Self, String> {
        Ok(Self {
            client: Client::builder()
                .timeout(Duration::from_secs(15))
                .connect_timeout(Duration::from_secs(5))
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(concat!("AML-TheLapboard/", env!("CARGO_PKG_VERSION")))
                .build()
                .map_err(|error| format!("Could not initialize HTTP client: {error}"))?,
            origin: origin.to_owned(),
        })
    }

    fn get(&self, url: reqwest::Url, limit: u64) -> Result<Vec<u8>, String> {
        let response = self
            .client
            .get(url)
            .send()
            .map_err(|error| format!("The Lapboard request failed: {error}"))?;
        if !response.status().is_success() {
            let retry = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .map(|value| format!(", Retry-After: {value}"))
                .unwrap_or_default();
            return Err(format!(
                "The Lapboard returned HTTP {}{retry}. Please retry later.",
                response.status()
            ));
        }
        if response
            .content_length()
            .is_some_and(|length| length > limit)
        {
            return Err("The Lapboard response is too large".into());
        }
        let mut bytes = Vec::new();
        response
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("Could not read The Lapboard response: {error}"))?;
        if bytes.len() as u64 > limit {
            return Err("The Lapboard response is too large".into());
        }
        Ok(bytes)
    }

    fn url(&self, path: &str) -> Result<reqwest::Url, String> {
        reqwest::Url::parse(&format!("{}{path}", self.origin))
            .map_err(|error| format!("Invalid API URL: {error}"))
    }

    pub fn catalog(&self) -> Result<BTreeMap<u32, Car>, String> {
        let mut cars = BTreeMap::new();
        let mut ids = HashSet::new();
        let mut expected = None;
        let mut page = 1;
        loop {
            let mut url = self.url("/api/collections/cars/records")?;
            url.query_pairs_mut().extend_pairs([
                ("page", page.to_string()),
                ("perPage", "500".into()),
                ("sort", "manufacturer,name,id".into()),
            ]);
            let response: CatalogPage = serde_json::from_slice(&self.get(url, MAX_JSON)?)
                .map_err(|error| format!("Invalid car catalog: {error}"))?;
            if response.page != page
                || response.total_pages > 32
                || response.total_items > 16_000
                || (response.total_pages == 0
                    && (response.total_items != 0 || !response.items.is_empty()))
                || (response.total_pages > 0 && page > response.total_pages)
                || expected
                    .is_some_and(|value| value != (response.total_pages, response.total_items))
            {
                return Err(
                    "The car catalog changed or returned invalid pagination. Please refresh."
                        .into(),
                );
            }
            expected = Some((response.total_pages, response.total_items));
            for car in response.items {
                if car.source_car_id == 0
                    || car.id.is_empty()
                    || car.collection_id.is_empty()
                    || car.name.trim().is_empty()
                    || car.manufacturer.trim().is_empty()
                    || !ids.insert(car.id.clone())
                    || cars.insert(car.source_car_id, car).is_some()
                {
                    return Err("The car catalog returned an invalid or duplicate car".into());
                }
            }
            if page >= response.total_pages {
                if cars.len() != response.total_items {
                    return Err("The car catalog changed while loading. Please refresh.".into());
                }
                return Ok(cars);
            }
            page += 1;
        }
    }

    pub fn records(&self, stock: bool, car_id: Option<u32>) -> Result<Vec<Record>, String> {
        let path = match car_id {
            Some(0) => return Err("Invalid car ID".into()),
            Some(id) => format!("/lapboard/v2/power/cars/{id}"),
            None => "/lapboard/v2/power".into(),
        };
        let mut url = self.url(&path)?;
        url.query_pairs_mut()
            .append_pair("board", if stock { "stock" } else { "all" });
        let data: Records = serde_json::from_slice(&self.get(url, MAX_JSON)?)
            .map_err(|error| format!("Invalid Power Laps response: {error}"))?;
        if data.records.len() > 4096
            || data.records.iter().any(|record| {
                record.header.car_id == 0
                    || car_id.is_some_and(|id| id != record.header.car_id)
                    || record.header.player_name.trim().is_empty()
                    || record.header.player_name.len() > 256
                    || record.lap.time_ms == 0
                    || record.lap.time_ms > 9_007_199_254_740_991
            })
        {
            return Err("Power Laps returned an invalid record or the wrong car".into());
        }
        Ok(data.records)
    }

    pub fn thumbnail(&self, car: &Car) -> Result<Option<String>, String> {
        if car.thumbnail_image.is_empty() {
            return Ok(None);
        }
        let mut url = self.url("/api/files/")?;
        url.path_segments_mut()
            .map_err(|_| "Invalid thumbnail URL")?
            .pop_if_empty()
            .extend([&car.collection_id, &car.id, &car.thumbnail_image]);
        let bytes = self.get(url, MAX_JSON)?;
        prepare_thumbnail(&bytes).map(Some)
    }
}

fn prepare_thumbnail(bytes: &[u8]) -> Result<String, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| format!("Invalid car thumbnail: {error}"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let mut image = reader
        .decode()
        .map_err(|error| format!("Could not decode car thumbnail: {error}"))?;
    if image.width() > 320 || image.height() > 180 {
        // Filter premultiplied channels so invisible RGB cannot bleed into car edges.
        let mut rgba = image.to_rgba32f();
        for pixel in rgba.pixels_mut() {
            let alpha = pixel.0[3];
            for channel in &mut pixel.0[..3] {
                *channel *= alpha;
            }
        }
        let mut resized = image::DynamicImage::ImageRgba32F(rgba)
            .resize(320, 180, image::imageops::FilterType::Triangle)
            .to_rgba32f();
        for pixel in resized.pixels_mut() {
            let alpha = pixel.0[3];
            if alpha > 0.0 {
                for channel in &mut pixel.0[..3] {
                    *channel /= alpha;
                }
            }
        }
        image = image::DynamicImage::ImageRgba32F(resized);
    }
    let mut encoded = std::io::Cursor::new(Vec::new());
    image
        .to_rgba8()
        .write_to(&mut encoded, image::ImageFormat::Png)
        .map_err(|error| format!("Could not prepare car thumbnail: {error}"))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(encoded.into_inner()))
}

pub fn best_cars(records: Vec<Record>) -> Vec<Record> {
    let mut cars = BTreeMap::<u32, Record>::new();
    for record in records {
        let entry = cars
            .entry(record.header.car_id)
            .or_insert_with(|| record.clone());
        if record.lap.time_ms < entry.lap.time_ms {
            *entry = record;
        }
    }
    let mut cars: Vec<_> = cars.into_values().collect();
    cars.sort_by_key(|record| (record.lap.time_ms, record.header.car_id));
    cars
}

pub fn best_players(records: Vec<Record>) -> Vec<Record> {
    let mut players = BTreeMap::<String, Record>::new();
    for record in records {
        let key = record
            .header
            .player_name
            .nfc()
            .collect::<String>()
            .to_lowercase();
        let entry = players.entry(key).or_insert_with(|| record.clone());
        if record.lap.time_ms < entry.lap.time_ms {
            *entry = record;
        }
    }
    let mut players: Vec<_> = players.into_values().collect();
    players.sort_by(|a, b| {
        a.lap
            .time_ms
            .cmp(&b.lap.time_ms)
            .then_with(|| a.header.player_name.cmp(&b.header.player_name))
    });
    players
}

pub fn time(ms: u64) -> String {
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

#[cfg(test)]
mod thumbnail_tests {
    use super::*;

    fn prepare(image: image::RgbaImage) -> image::RgbaImage {
        let mut source = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut source, image::ImageFormat::Png)
            .unwrap();
        let encoded = prepare_thumbnail(source.get_ref()).unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        assert_eq!(
            image::guess_format(&bytes).unwrap(),
            image::ImageFormat::Png
        );
        image::load_from_memory(&bytes).unwrap().to_rgba8()
    }

    #[test]
    fn preserves_transparent_and_partial_alpha_without_upscaling() {
        let mut source = image::RgbaImage::from_pixel(256, 144, image::Rgba([255, 0, 255, 0]));
        source.put_pixel(128, 72, image::Rgba([20, 40, 60, 128]));
        source.put_pixel(129, 72, image::Rgba([255, 255, 255, 255]));
        let prepared = prepare(source.clone());
        assert_eq!(prepared, source);
    }

    #[test]
    fn caps_size_one_third_smaller_and_prevents_hidden_color_bleed() {
        let source = image::RgbaImage::from_fn(640, 360, |x, _| {
            if x % 2 == 0 {
                image::Rgba([0, 0, 255, 255])
            } else {
                image::Rgba([255, 0, 0, 0])
            }
        });
        let prepared = prepare(source);
        assert_eq!(prepared.dimensions(), (320, 180));
        let pixel = prepared.get_pixel(160, 90).0;
        assert_eq!(&pixel[..3], &[0, 0, 255]);
        assert!((127..=128).contains(&pixel[3]));
    }
}
