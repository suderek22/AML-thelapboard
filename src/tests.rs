use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;

fn record(id: u32, player: &str, ms: u64) -> Record {
    Record {
        header: api::Header {
            car_id: id,
            player_name: player.into(),
        },
        lap: api::Lap { time_ms: ms },
    }
}

fn car(id: u32, name: &str) -> Car {
    Car {
        id: format!("car{id}"),
        collection_id: "cars".into(),
        source_car_id: id,
        manufacturer: "Maker".into(),
        name: name.into(),
        thumbnail_image: String::new(),
    }
}

fn mock(responses: Vec<(&str, u16, String)>) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let responses: Vec<_> = responses
        .into_iter()
        .map(|(path, status, body)| (path.to_owned(), status, body))
        .collect();
    let thread = std::thread::spawn(move || {
        for (expected, status, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            loop {
                let mut buffer = [0; 1024];
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8(request).unwrap();
            assert!(
                request.starts_with(&format!("GET {expected} HTTP/1.1\r\n")),
                "{request}"
            );
            write!(stream, "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    (origin, thread)
}

#[test]
fn ranks_best_car_and_player_times_with_unicode_and_ties() {
    let cars = api::best_cars(vec![
        record(2, "B", 70000),
        record(1, "A", 65000),
        record(2, "C", 60000),
        record(3, "D", 65000),
    ]);
    assert_eq!(
        cars.iter()
            .map(|record| record.header.car_id)
            .collect::<Vec<_>>(),
        [2, 1, 3]
    );
    let players = api::best_players(vec![
        record(1, "Jos\u{e9}", 65000),
        record(1, "JOSE\u{301}", 60000),
        record(1, "A", 59000),
    ]);
    assert_eq!(players.len(), 2);
    assert_eq!(players[0].header.player_name, "A");
    assert_eq!(players[1].lap.time_ms, 60000);
    assert_eq!(api::time(59979), "0:59.979");
    assert_eq!(api::time(155215), "2:35.215");
}

#[test]
fn catalog_reads_all_pages_and_stock_requests_use_server_filter() {
    let page =
        |page, items| json!({"page":page,"totalPages":2,"totalItems":2,"items":items}).to_string();
    let item = |id| {
        json!({"id":format!("car{id}"),"collectionId":"cars","source_car_id":id,
        "manufacturer":"Maker","name":"Model","thumbnail_image":""})
    };
    let records =
        json!({"records":[{"header":{"carId":1,"playerName":"Player"},"lap":{"timeMs":59979}}]})
            .to_string();
    let (origin, server) = mock(vec![
        (
            "/api/collections/cars/records?page=1&perPage=500&sort=manufacturer%2Cname%2Cid",
            200,
            page(1, vec![item(1)]),
        ),
        (
            "/api/collections/cars/records?page=2&perPage=500&sort=manufacturer%2Cname%2Cid",
            200,
            page(2, vec![item(2)]),
        ),
        ("/lapboard/v2/power?board=stock", 200, records.clone()),
        ("/lapboard/v2/power/cars/1?board=all", 200, records),
    ]);
    let api = Api::new(&origin).unwrap();
    assert_eq!(api.catalog().unwrap().len(), 2);
    assert_eq!(api.records(true, None).unwrap()[0].lap.time_ms, 59979);
    assert_eq!(api.records(false, Some(1)).unwrap().len(), 1);
    server.join().unwrap();
}

#[test]
fn rejects_wrong_car_invalid_records_and_changed_catalog() {
    let (origin, server) = mock(vec![
        (
            "/lapboard/v2/power/cars/1?board=stock",
            200,
            json!({"records":[{"header":{"carId":2,"playerName":"P"},"lap":{"timeMs":10}}]})
                .to_string(),
        ),
        (
            "/lapboard/v2/power?board=all",
            200,
            json!({"records":[{"header":{"carId":1,"playerName":"P"},"lap":{"timeMs":0}}]})
                .to_string(),
        ),
        (
            "/api/collections/cars/records?page=1&perPage=500&sort=manufacturer%2Cname%2Cid",
            200,
            json!({"page":2,"totalPages":2,"totalItems":0,"items":[]}).to_string(),
        ),
        ("/lapboard/v2/power?board=all", 503, "{}".into()),
    ]);
    let api = Api::new(&origin).unwrap();
    assert!(
        api.records(true, Some(1))
            .unwrap_err()
            .contains("wrong car")
    );
    assert!(
        api.records(false, None)
            .unwrap_err()
            .contains("invalid record")
    );
    assert!(api.catalog().unwrap_err().contains("pagination"));
    assert!(api.records(false, None).unwrap_err().contains("503"));
    server.join().unwrap();
}

#[test]
fn render_filter_selection_and_failures_keep_correct_board_details() {
    let mut state = State::default();
    state.catalog.insert(1, car(1, "Alpha"));
    state.catalog.insert(2, car(2, "Beta"));
    state.boards.insert(
        false,
        Ok(vec![record(1, "A", 59979), record(2, "B", 65000)]),
    );
    state.boards.insert(true, Ok(vec![record(2, "C", 70000)]));
    state.details.insert(
        (false, 1),
        Ok(Details {
            records: vec![record(1, "A", 59979)],
            thumbnail: Ok(None),
        }),
    );
    state.details.insert((false, 2), Err("HTTP 503".into()));
    state.details.insert(
        (true, 2),
        Ok(Details {
            records: vec![record(2, "C", 70000)],
            thumbnail: Err("HTTP 404".into()),
        }),
    );
    let view = state.render().unwrap();
    assert_eq!(
        view["widgets"][6]["left"][0]["rows"][0]["cells"],
        json!(["1", "Maker Alpha", "0:59.979"])
    );
    assert_eq!(
        view["widgets"][6]["right"][3]["rows"][0]["cells"],
        json!(["1", "A", "0:59.979"])
    );
    state.event(&json!({"id":"search","value":"BETA"})).unwrap();
    let view = state.render().unwrap();
    assert_eq!(view["widgets"][6]["left"][0]["rows"][0]["cells"][0], "2");
    assert!(view.to_string().contains("Retry car details"));
    assert!(state.event(&json!({"id":"cars","value":"1"})).is_err());
    state.event(&json!({"id":"stock","value":true})).unwrap();
    let view = state.render().unwrap();
    assert_eq!(view["widgets"][6]["right"][3]["rows"][0]["cells"][1], "C");
    assert!(view.to_string().contains("Thumbnail unavailable: HTTP 404"));
    state
        .event(&json!({"id":"search","value":"missing"}))
        .unwrap();
    assert!(
        state
            .render()
            .unwrap()
            .to_string()
            .contains("No cars match")
    );
    assert_eq!(state.selected, None);
    assert!(state.event(&json!({"id":"stock","value":"true"})).is_err());
}

#[test]
fn completion_of_old_board_does_not_replace_active_filter() {
    let mut state = State {
        stock: true,
        ..State::default()
    };
    let (sender, receiver) = mpsc::channel();
    state.worker = Some((Job::Board(false), receiver));
    sender
        .send(Completion::Board(Ok(Board {
            catalog: Catalog::new(),
            records: vec![record(1, "A", 10)],
        })))
        .unwrap();
    state.poll();
    assert!(state.stock);
    assert!(state.boards.contains_key(&false));
    assert!(!state.boards.contains_key(&true));
    assert!(state.visible().is_empty());
    let (sender, receiver) = mpsc::channel();
    state.worker = Some((Job::Car(true, 2), receiver));
    drop(sender);
    state.poll();
    assert!(
        matches!(state.details.get(&(true, 2)), Some(Err(error)) if error.contains("stopped unexpectedly"))
    );
}

#[test]
fn refresh_is_throttled_and_ffi_reports_malformed_requests() {
    let mut state = State::default();
    state.refreshed.insert(false, Instant::now());
    assert!(
        state.event(&json!({"id":"refresh"})).unwrap()["status"]
            .as_str()
            .unwrap()
            .contains("15 seconds")
    );
    let invalid = c"{";
    let response = unsafe { CStr::from_ptr(invoke(invalid.as_ptr())) };
    assert!(
        response
            .to_str()
            .unwrap()
            .contains("Invalid plugin request")
    );
    let request = c"{\"method\":\"contributions\"}";
    let response = unsafe { CStr::from_ptr(invoke(request.as_ptr())) };
    assert!(response.to_str().unwrap().contains("The Lapboard"));
    assert_eq!(
        unsafe { CStr::from_ptr(DESCRIPTOR.repository) }
            .to_str()
            .unwrap(),
        "suderek22/AML-thelapboard"
    );
}

#[test]
#[ignore = "requires live access to thelapboard.com"]
fn live_public_apis_load_both_boards_player_times_and_thumbnail() {
    let api = Api::new(api::ORIGIN).unwrap();
    let catalog = api.catalog().unwrap();
    assert!(!catalog.is_empty());
    for stock in [false, true] {
        let board = api::best_cars(api.records(stock, None).unwrap());
        assert!(!board.is_empty());
        let id = board[0].header.car_id;
        let players = api::best_players(api.records(stock, Some(id)).unwrap());
        assert!(!players.is_empty());
        assert!(
            players
                .windows(2)
                .all(|pair| pair[0].lap.time_ms <= pair[1].lap.time_ms)
        );
        let car = catalog
            .get(&id)
            .expect("Top car must have catalog metadata");
        use base64::Engine;
        let thumbnail = api
            .thumbnail(car)
            .unwrap()
            .expect("Top car must have a thumbnail");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(thumbnail)
            .unwrap();
        assert_eq!(
            image::guess_format(&bytes).unwrap(),
            image::ImageFormat::Png
        );
        let image = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert!(image.width() <= 320 && image.height() <= 180);
        if id == 2046 {
            assert_eq!(image.dimensions(), (256, 144));
            assert_eq!(image.get_pixel(0, 0).0[3], 0);
        }
        println!(
            "{}: {} cars; {}: {} players, best {}",
            if stock { "stock" } else { "all" },
            board.len(),
            car.label(),
            players.len(),
            api::time(players[0].lap.time_ms)
        );
    }
}
