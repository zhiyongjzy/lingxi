use super::*;
use std::sync::mpsc;
use worker::{Control, Message};

fn state() -> (State, mpsc::Receiver<Message>) {
    let (control, receiver) = Control::fixture();
    (
        State {
            control: Some(control),
            ..Default::default()
        },
        receiver,
    )
}
fn take(receiver: &mpsc::Receiver<Message>) -> Job {
    match receiver.try_recv().unwrap() {
        Message::Run(job) => job,
        Message::Stop => panic!("unexpected stop"),
    }
}
#[test]
fn repeated_volume_merges_without_crossing_a_direction_or_mute_boundary() {
    let (mut state, receiver) = state();
    let config = MediaConfig::default();
    let now = Instant::now();
    state.enqueue(Action::VolumeUp, None, &config).unwrap();
    state.dispatch(now);
    let first = take(&receiver);
    for _ in 0..9 {
        state.enqueue(Action::VolumeUp, None, &config).unwrap();
    }
    state.enqueue(Action::VolumeDown, None, &config).unwrap();
    state.enqueue(Action::ToggleMute, None, &config).unwrap();
    state.enqueue(Action::VolumeUp, None, &config).unwrap();
    assert_eq!(
        state
            .pending
            .iter()
            .map(|job| job.operation)
            .collect::<Vec<_>>(),
        [
            Operation::Adjust(45),
            Operation::Adjust(-5),
            Operation::ToggleMute,
            Operation::Adjust(5)
        ]
    );
    assert_eq!(
        state.deadline(),
        None,
        "a worker completion, not a poll timer, wakes an in-flight job"
    );
    state.complete(Event {
        job: first,
        result: Ok(Reading::Volume(Volume {
            percent: 100,
            muted: false,
        })),
    });
    assert_eq!(state.deadline(), Some(now + DISPATCH_INTERVAL));
    state.dispatch(now);
    assert!(receiver.try_recv().is_err());
    state.dispatch(now + DISPATCH_INTERVAL);
    assert_eq!(take(&receiver).operation, Operation::Adjust(45));
}
#[test]
fn queue_is_bounded_even_when_the_backend_stops_responding() {
    let (mut state, _) = state();
    let config = MediaConfig::default();
    for _ in 0..10_000 {
        state.enqueue(Action::VolumeUp, None, &config).unwrap();
    }
    assert_eq!(state.pending.len(), 1);
    assert_eq!(state.pending[0].operation, Operation::Adjust(1000));
    for _ in 1..MAX_PENDING {
        state.enqueue(Action::ToggleMute, None, &config).unwrap();
    }
    assert!(
        state
            .enqueue(Action::ToggleMicrophoneMute, None, &config)
            .is_err()
    );
    assert_eq!(state.pending.len(), MAX_PENDING);
    assert!(
        state
            .pending
            .iter()
            .skip(1)
            .all(|job| job.operation == Operation::ToggleMute)
    );
}
#[test]
fn cancellation_rejects_old_results_and_resumes_only_after_the_old_job_finishes() {
    let (mut state, receiver) = state();
    let config = MediaConfig::default();
    let now = Instant::now();
    state.enqueue(Action::VolumeUp, None, &config).unwrap();
    state.dispatch(now);
    let old = take(&receiver);
    state.enqueue(Action::VolumeUp, None, &config).unwrap();
    state.cancel();
    assert!(state.pending.is_empty());
    state
        .enqueue(Action::ToggleMicrophoneMute, None, &config)
        .unwrap();
    state.dispatch(now);
    assert!(receiver.try_recv().is_err());
    assert!(
        state
            .complete(Event {
                job: old,
                result: Ok(Reading::Volume(Volume {
                    percent: 50,
                    muted: false
                }))
            })
            .is_none()
    );
    assert_eq!(state.volumes, [None; 2]);
    state.dispatch(now);
    let next = take(&receiver);
    assert_ne!(next.generation, old.generation);
    assert_eq!(next.target, Target::Microphone);
}
#[test]
fn stale_speaker_result_does_not_replace_the_latest_microphone_feedback() {
    let (mut state, receiver) = state();
    let config = MediaConfig::default();
    let now = Instant::now();
    state
        .enqueue(Action::VolumeUp, Some(OutputId(1)), &config)
        .unwrap();
    state.dispatch(now);
    let job = take(&receiver);
    state
        .enqueue(Action::ToggleMicrophoneMute, Some(OutputId(2)), &config)
        .unwrap();
    assert!(
        state
            .complete(Event {
                job,
                result: Ok(Reading::Volume(Volume {
                    percent: 40,
                    muted: false
                }))
            })
            .is_none()
    );
    assert_eq!(
        state.volumes[0],
        Some(Volume {
            percent: 40,
            muted: false
        })
    );
    state.dispatch(now + DISPATCH_INTERVAL);
    let job = take(&receiver);
    assert!(
        state
            .complete(Event {
                job,
                result: Ok(Reading::Volume(Volume {
                    percent: 80,
                    muted: true
                }))
            })
            .is_some()
    );
    assert_eq!(state.deadline(), None);
}

#[test]
fn brightness_steps_merge_without_crossing_audio_or_direction_boundaries() {
    let (mut state, receiver) = state();
    let config = MediaConfig::default();
    let now = Instant::now();
    state.enqueue(Action::BrightnessUp, None, &config).unwrap();
    state.dispatch(now);
    let first = take(&receiver);
    for _ in 0..9 {
        state.enqueue(Action::BrightnessUp, None, &config).unwrap();
    }
    state
        .enqueue(Action::BrightnessDown, None, &config)
        .unwrap();
    state.enqueue(Action::VolumeUp, None, &config).unwrap();
    assert_eq!(
        state
            .pending
            .iter()
            .map(|job| job.operation)
            .collect::<Vec<_>>(),
        [
            Operation::Brightness {
                steps: 9,
                percent: 5
            },
            Operation::Brightness {
                steps: -1,
                percent: 5
            },
            Operation::Adjust(5),
        ]
    );
    assert_eq!(state.deadline(), None);
    state.complete(Event {
        job: first,
        result: Ok(Reading::Brightness(Brightness {
            percent: 55,
            device: "panel".into(),
        })),
    });
    assert_eq!(state.brightness.as_ref().unwrap().percent, 55);
    assert_eq!(state.volumes, [None; 2]);
    state.dispatch(now + DISPATCH_INTERVAL);
    assert_eq!(take(&receiver).target, Target::Backlight);
}

#[test]
fn unavailable_or_cancelled_backlight_does_not_disable_audio_or_accept_stale_feedback() {
    let (mut state, receiver) = state();
    let config = MediaConfig::default();
    let now = Instant::now();
    state
        .enqueue(Action::BrightnessDown, None, &config)
        .unwrap();
    state.dispatch(now);
    let job = take(&receiver);
    state.complete(Event {
        job,
        result: Err(Failure::Unavailable("No backlight".into())),
    });
    assert!(state.active(&config));
    state.enqueue(Action::VolumeUp, None, &config).unwrap();
    state.dispatch(now + DISPATCH_INTERVAL);
    let audio = take(&receiver);
    assert_eq!(audio.target, Target::Output);
    state.complete(Event {
        job: audio,
        result: Ok(Reading::Volume(Volume {
            percent: 40,
            muted: false,
        })),
    });
    state.enqueue(Action::BrightnessUp, None, &config).unwrap();
    state.dispatch(now + DISPATCH_INTERVAL * 2);
    let old = take(&receiver);
    state.cancel();
    assert!(
        state
            .complete(Event {
                job: old,
                result: Ok(Reading::Brightness(Brightness {
                    percent: 70,
                    device: "panel".into()
                }))
            })
            .is_none()
    );
    assert!(state.brightness.is_none());
    assert_eq!(state.volumes[0].unwrap().percent, 40);
    assert_eq!(state.deadline(), None);
}
