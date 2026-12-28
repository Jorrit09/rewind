use super::*;

#[test]
fn a_part_plays_over_and_over() {
    let now = Instant::now();
    let mut state = State {
        duration: 10.0,
        range: Some((2.0, 4.0)),
        playing: true,
        ..State::default()
    };
    state.clock.set(3.9, now);
    state.clock.run(now);
    assert!(state.frame(now).is_none() && state.target.is_none());
    let later = now + Duration::from_millis(200);
    state.frame(later);
    assert_eq!(state.target, Some(Target::At(2.0)));
    assert!(state.playing && state.holding);

    state.pause(later);
    state.clock.set(4.0, later);
    state.holding = false;
    state.target = None;
    state.play(later);
    assert_eq!(state.target, Some(Target::At(2.0)));

    state.open(None, later);
    assert_eq!(state.range, None);
}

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
