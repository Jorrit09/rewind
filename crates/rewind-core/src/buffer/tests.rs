use std::sync::Arc;
use std::time::Duration;

use super::*;

const FPS: u64 = 25;
const FRAME_TICKS: u64 = 10_000_000 / FPS;
const GOP: u64 = FPS;
const AUDIO_CHUNK: Duration = Duration::from_millis(10);

type Buffer = ReplayBuffer<&'static str>;

fn at(ticks: u64) -> Timestamp {
    Timestamp::from_ticks(ticks)
}

fn frame_at(index: u64) -> Timestamp {
    at(1_000_000_000 + index * FRAME_TICKS)
}

fn frame(index: u64) -> VideoPacket {
    Packet {
        pts: frame_at(index),
        dts: frame_at(index),
        duration: Duration::from_nanos(FRAME_TICKS * 100),
        keyframe: index.is_multiple_of(GOP),
        data: Arc::from(vec![0u8; 1000]),
    }
}

fn delta(index: u64) -> VideoPacket {
    VideoPacket {
        keyframe: false,
        ..frame(index)
    }
}

fn audio_chunk(start: Timestamp) -> AudioPacket {
    AudioPacket::audio(start, AUDIO_CHUNK, Arc::from(vec![0.0f32; 960]))
}

fn buffer(seconds: u64) -> Buffer {
    let mut buffer = ReplayBuffer::new(Duration::from_secs(seconds), 1);
    buffer.start_segment("1080p");
    buffer
}

fn push_frames(buffer: &mut Buffer, frames: std::ops::Range<u64>) {
    for i in frames {
        buffer.push_video(frame(i)).unwrap();
    }
}

fn push_audio_until(buffer: &mut Buffer, track: usize, from: Timestamp, until: Timestamp) {
    let mut t = from;
    while t < until {
        buffer.push_audio(track, audio_chunk(t)).unwrap();
        t = t.saturating_add(AUDIO_CHUNK);
    }
}

#[test]
fn empty_buffer_has_no_clip() {
    let buffer = buffer(10);
    assert!(buffer.snapshot().is_none());
    assert_eq!(buffer.memory_bytes(), 0);

    let unstarted = Buffer::new(Duration::from_secs(10), 0);
    assert!(unstarted.snapshot().is_none());
}

#[test]
fn video_without_a_segment_fails() {
    let mut buffer = Buffer::new(Duration::from_secs(10), 1);
    assert_eq!(buffer.push_video(frame(0)), Err(PushError::NoSegment));
    assert!(buffer.push_audio(0, audio_chunk(at(0))).is_ok());
}

#[test]
fn frames_before_the_first_keyframe_are_dropped() {
    let mut buffer = buffer(10);
    push_frames(&mut buffer, 5..GOP);
    assert!(buffer.snapshot().is_none());
    assert_eq!(buffer.memory_bytes(), 0);

    push_frames(&mut buffer, GOP..GOP + 3);
    let clip = buffer.snapshot().unwrap();
    assert_eq!(clip.video.len(), 3);
    assert!(clip.video[0].keyframe);
}

#[test]
fn full_buffer_keeps_the_window_and_starts_on_a_keyframe() {
    let mut buffer = buffer(10);
    push_frames(&mut buffer, 0..30 * FPS);

    let clip = buffer.snapshot().unwrap();
    assert!(clip.video[0].keyframe);
    let duration = clip.duration();
    assert!(duration >= Duration::from_secs(10), "{duration:?}");
    assert!(duration <= Duration::from_secs(11), "{duration:?}");
    assert_eq!(clip.video.iter().filter(|p| p.keyframe).count(), 11);
}

#[test]
fn cutoff_on_a_keyframe_starts_the_clip_there() {
    let mut buffer = buffer(1);
    push_frames(&mut buffer, 0..2 * GOP + 1);

    let clip = buffer.snapshot().unwrap();
    assert_eq!(clip.video[0], frame(GOP));
    assert_eq!(clip.video.len() as u64, GOP + 1);
}

#[test]
fn irregular_keyframes_still_cover_the_window() {
    let mut buffer = buffer(2);
    let keyframes = [0, 7, 9, 40, 41, 90, 160, 161, 170];
    for i in 0..200 {
        let packet = VideoPacket {
            keyframe: keyframes.contains(&i),
            ..frame(i)
        };
        buffer.push_video(packet).unwrap();
    }
    let clip = buffer.snapshot().unwrap();
    assert_eq!(
        clip.video[0],
        VideoPacket {
            keyframe: true,
            ..frame(90)
        }
    );
    assert!(clip.duration() >= Duration::from_secs(2));
}

#[test]
fn a_group_without_keyframes_is_bounded() {
    let mut buffer = buffer(1);
    buffer.push_video(frame(0)).unwrap();
    for i in 1..10 * FPS {
        buffer.push_video(delta(i)).unwrap();
    }
    assert!(buffer.memory_bytes() <= (2 * FPS * 1000) as usize + 1000);

    buffer
        .push_video(VideoPacket {
            keyframe: true,
            ..frame(10 * FPS)
        })
        .unwrap();
    assert_eq!(buffer.snapshot().unwrap().video.len(), 1);
}

#[test]
fn memory_stays_bounded_over_a_long_session() {
    let mut buffer = buffer(10);
    push_frames(&mut buffer, 0..60 * FPS);
    let after_one_minute = buffer.memory_bytes();
    push_frames(&mut buffer, 60 * FPS..600 * FPS);
    assert_eq!(buffer.memory_bytes(), after_one_minute);
    assert!(after_one_minute <= (11 * FPS * 1000) as usize);
}

#[test]
fn packets_out_of_decode_order_are_rejected() {
    let mut buffer = buffer(10);
    push_frames(&mut buffer, 0..5);
    assert_eq!(buffer.push_video(frame(4)), Err(PushError::OutOfOrder));
    assert_eq!(buffer.push_video(frame(2)), Ok(()));
    assert_eq!(buffer.push_video(frame(5)), Ok(()));
    assert_eq!(buffer.snapshot().unwrap().video.len(), 5);
}

#[test]
fn after_a_rejected_frame_video_waits_for_the_next_keyframe() {
    let mut buffer = buffer(10);
    push_frames(&mut buffer, 0..5);
    assert!(buffer.push_video(frame(4)).is_err());

    push_frames(&mut buffer, 5..GOP + 2);
    let clip = buffer.snapshot().unwrap();
    assert_eq!(clip.video.len(), 7);
    assert_eq!(clip.video[5], frame(GOP));
}

#[test]
fn b_frames_with_reordered_pts_are_accepted() {
    let mut buffer = buffer(10);
    push_frames(&mut buffer, 0..1);
    buffer
        .push_video(VideoPacket {
            pts: frame_at(3),
            ..delta(1)
        })
        .unwrap();
    buffer
        .push_video(VideoPacket {
            pts: frame_at(2),
            ..delta(2)
        })
        .unwrap();
    assert_eq!(buffer.snapshot().unwrap().video.len(), 3);
}

#[test]
fn leading_frames_of_an_open_group_are_left_out() {
    let mut buffer = buffer(1);
    push_frames(&mut buffer, 0..GOP);
    buffer
        .push_video(VideoPacket {
            pts: frame_at(GOP + 2),
            ..frame(GOP)
        })
        .unwrap();
    buffer
        .push_video(VideoPacket {
            pts: frame_at(GOP),
            ..delta(GOP + 1)
        })
        .unwrap();
    buffer
        .push_video(VideoPacket {
            pts: frame_at(GOP + 1),
            ..delta(GOP + 2)
        })
        .unwrap();
    push_frames(&mut buffer, GOP + 3..2 * GOP + 5);

    let clip = buffer.snapshot().unwrap();
    assert_eq!(clip.first_frame(), Some(frame_at(GOP + 2)));
    assert!(clip.video.iter().all(|p| p.pts >= frame_at(GOP + 2)));
}

#[test]
fn new_segment_replaces_the_video_and_keeps_audio() {
    let mut buffer = buffer(10);
    push_frames(&mut buffer, 0..3 * GOP);
    push_audio_until(&mut buffer, 0, frame_at(0), frame_at(3 * GOP));
    buffer.start_segment("1440p");
    assert!(buffer.snapshot().is_none());

    push_frames(&mut buffer, 3 * GOP..3 * GOP + 2);
    push_audio_until(&mut buffer, 0, frame_at(3 * GOP), frame_at(3 * GOP + 2));
    let clip = buffer.snapshot().unwrap();
    assert_eq!(clip.config, "1440p");
    assert_eq!(clip.video.len(), 2);
    assert!(clip.audio[0][0].end() > frame_at(3 * GOP));
    assert!(clip.audio[0][0].pts <= frame_at(3 * GOP));
}

#[test]
fn audio_is_trimmed_to_the_first_video_frame() {
    let mut buffer = buffer(1);
    let mut t = frame_at(0).saturating_sub(Duration::from_millis(500));
    let mut next_frame = 0;
    while t < frame_at(3 * GOP) {
        while frame_at(next_frame) <= t {
            buffer.push_video(frame(next_frame)).unwrap();
            next_frame += 1;
        }
        buffer.push_audio(0, audio_chunk(t)).unwrap();
        t = t.saturating_add(AUDIO_CHUNK);
    }

    let clip = buffer.snapshot().unwrap();
    let start = clip.first_frame().unwrap();
    let audio = &clip.audio[0];
    assert!(audio[0].pts <= start && audio[0].end() > start);
    assert!(audio.last().unwrap().end() >= clip.video.last().unwrap().pts);
}

#[test]
fn audio_without_video_follows_the_window() {
    let mut buffer = buffer(1);
    push_audio_until(&mut buffer, 0, at(0), at(50_000_000));
    assert!(buffer.snapshot().is_none());
    assert_eq!(buffer.memory_bytes(), 101 * 960 * 4);
}

#[test]
fn stopped_video_does_not_hold_audio_back() {
    let mut buffer = buffer(2);
    push_frames(&mut buffer, 0..2 * GOP);
    push_audio_until(&mut buffer, 0, frame_at(0), frame_at(600 * FPS));

    assert!(buffer.snapshot().is_none());
    assert!(buffer.memory_bytes() <= 201 * 960 * 4);
}

#[test]
fn audio_tracks_can_be_added_and_removed() {
    let mut buffer = buffer(10);
    assert_eq!(
        buffer.push_audio(1, audio_chunk(at(0))),
        Err(PushError::UnknownTrack(1))
    );

    buffer.set_audio_tracks(2);
    push_frames(&mut buffer, 0..GOP);
    push_audio_until(&mut buffer, 0, frame_at(0), frame_at(GOP));
    push_audio_until(&mut buffer, 1, frame_at(10), frame_at(GOP));
    let clip = buffer.snapshot().unwrap();
    assert_eq!(clip.audio.len(), 2);
    assert!(clip.audio[1].len() < clip.audio[0].len());

    buffer.set_audio_tracks(1);
    assert_eq!(buffer.snapshot().unwrap().audio.len(), 1);
}

#[test]
fn audio_out_of_order_is_rejected() {
    let mut buffer = buffer(10);
    buffer.push_audio(0, audio_chunk(at(100))).unwrap();
    assert_eq!(
        buffer.push_audio(0, audio_chunk(at(100))),
        Err(PushError::OutOfOrder)
    );
    assert_eq!(
        buffer.push_audio(0, audio_chunk(at(50))),
        Err(PushError::OutOfOrder)
    );
}

#[test]
fn shrinking_the_window_trims_at_once() {
    let mut buffer = buffer(10);
    push_frames(&mut buffer, 0..10 * FPS);
    let before = buffer.memory_bytes();

    buffer.set_window(Duration::from_secs(2));
    assert_eq!(buffer.window(), Duration::from_secs(2));
    assert!(buffer.memory_bytes() < before);
    assert!(buffer.snapshot().unwrap().duration() <= Duration::from_secs(3));
}

#[test]
fn growing_the_window_fills_up_over_time() {
    let mut buffer = buffer(2);
    push_frames(&mut buffer, 0..10 * FPS);
    buffer.set_window(Duration::from_secs(5));
    assert!(buffer.snapshot().unwrap().duration() <= Duration::from_secs(3));

    push_frames(&mut buffer, 10 * FPS..20 * FPS);
    assert!(buffer.snapshot().unwrap().duration() >= Duration::from_secs(5));
}

#[test]
fn clear_empties_everything() {
    let mut buffer = buffer(10);
    push_frames(&mut buffer, 0..GOP);
    push_audio_until(&mut buffer, 0, frame_at(0), frame_at(GOP));
    buffer.clear();
    assert!(buffer.snapshot().is_none());
    assert_eq!(buffer.memory_bytes(), 0);
    assert_eq!(buffer.push_video(frame(GOP)), Err(PushError::NoSegment));
}

#[test]
fn snapshot_shares_packet_data_and_leaves_the_buffer_intact() {
    let mut buffer = buffer(10);
    push_frames(&mut buffer, 0..GOP);
    let first = buffer.snapshot().unwrap();
    let second = buffer.snapshot().unwrap();
    assert!(Arc::ptr_eq(&first.video[0].data, &second.video[0].data));
    assert_eq!(first.video.len(), second.video.len());
}

#[test]
fn a_still_screen_keeps_the_clip_as_long_as_the_sound() {
    let mut buffer = buffer(4);
    push_frames(&mut buffer, 0..3 * FPS);
    let last_frame = frame_at(3 * FPS);
    let sound_end = last_frame.saturating_add(Duration::from_secs(2));
    push_audio_until(&mut buffer, 0, frame_at(0), sound_end);

    let clip = buffer.snapshot().unwrap();
    assert_eq!(clip.end(), Some(sound_end));
    assert_eq!(clip.duration(), Duration::from_secs(4));
}

#[test]
fn a_new_encoder_with_the_same_format_goes_on_with_the_clip() {
    let mut buffer = buffer(10);
    push_frames(&mut buffer, 0..2 * GOP + 5);
    buffer.start_segment("1080p");
    assert_eq!(buffer.snapshot().unwrap().video.len() as u64, 2 * GOP + 5);

    buffer.push_video(delta(2 * GOP + 6)).unwrap();
    push_frames(&mut buffer, 3 * GOP..4 * GOP);
    let clip = buffer.snapshot().unwrap();
    assert_eq!(clip.first_frame(), Some(frame_at(0)));
    assert_eq!(clip.end(), Some(frame_at(4 * GOP)));
    assert_eq!(clip.video.len() as u64, 3 * GOP + 5);
    assert!(clip.video[2 * GOP as usize + 5].keyframe);
}

#[test]
fn a_new_encoder_with_another_format_starts_a_new_clip() {
    let mut buffer = buffer(10);
    push_frames(&mut buffer, 0..GOP);
    buffer.start_segment("1440p");
    assert!(buffer.snapshot().is_none());
    push_frames(&mut buffer, GOP..2 * GOP);
    let clip = buffer.snapshot().unwrap();
    assert_eq!(clip.config, "1440p");
    assert_eq!(clip.first_frame(), Some(frame_at(GOP)));
}

#[test]
fn a_long_break_leaves_nothing_of_what_was_before_it() {
    let mut buffer = buffer(2);
    push_frames(&mut buffer, 0..GOP);
    buffer.start_segment("1080p");
    push_frames(&mut buffer, 10 * GOP..11 * GOP);
    let clip = buffer.snapshot().unwrap();
    assert_eq!(clip.first_frame(), Some(frame_at(10 * GOP)));
}
