//! `core/parsec-idd.h`, the driver's header for programs in C and C++,
//! compiled as they compile it (`build.rs`) and run here: its displays on a
//! driver and a desktop made up for it, its frames against the driver's own
//! half of them. The library itself is empty.
#![cfg(all(test, windows, target_env = "msvc"))]

/// The driver's own half of direct frames.
#[path = "../../idd/src/frames.rs"]
#[allow(dead_code)]
mod driver;

/// What a reader goes through, ours in Rust as well.
#[path = "../../parsec-idd/src/frames/scenes.rs"]
mod scenes;

mod awake;
mod d3d12;
mod desktop;
mod header;

use parsec_idd::frames::{NoFrames, Waited};

macro_rules! play {
    ($($scene:ident)*) => {
        $(#[test]
        fn $scene() {
            scenes::$scene::<header::Frames>();
        })*
    };
}

play! {
    pictures_come_as_windows_drew_them
    hdr_comes_and_goes_from_one_picture_to_the_next
    a_picture_taken_too_late_is_told
    a_texture_unlike_the_picture_is_refused
    a_still_desktops_picture_is_given_to_who_asks_later
    the_end_of_a_swapchain_and_of_its_monitor_are_told
    protected_content_is_told
    pictures_that_cant_be_shared_are_told
    a_device_on_another_gpu_is_told
    the_pointer_comes_beside_the_pictures
    what_is_not_taken_is_told_once
    every_reader_wakes
    who_may_read_is_the_drivers_to_say
    the_sharing_ends_when_it_should
    the_drivers_end_is_told_to_every_reader
    a_driver_that_ends_as_it_writes_is_told
    a_slow_gpu_is_waited_for
}
