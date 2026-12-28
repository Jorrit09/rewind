use super::*;

#[test]
fn a_part_without_pictures_does_not_stop_the_clock() {
    let now = Instant::now();
    let mut state = State {
        duration: 10.0,
        playing: true,
        ..State::default()
    };
    state.seek(Target::At(8.0), now);
    let serial = state.video_serial;
    let shared = Shared {
        state: Mutex::new(state),
        changed: Condvar::new(),
        redraw: Box::new(|| {}),
        output: Mutex::new(None),
    };
    push(&shared, serial - 1, Vec::new(), None);
    assert!(shared.lock().holding, "that was for an older request");
    no_more(&shared, serial);
    push(&shared, serial, Vec::new(), None);
    let mut state = shared.lock();
    assert!(!state.holding && state.clock.running());
    let now = Instant::now();
    assert!(state.next_draw(now).unwrap() > Duration::from_millis(20));
    state.pause(now);
    assert_eq!(state.next_draw(now), None);
}
