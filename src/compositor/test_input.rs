//! Backend-shaped synthetic events use the production keyboard and pointer router.
use smithay::backend::input::*;
use smithay::input::keyboard::Keycode;

#[derive(PartialEq, Eq, Hash)]
pub struct TestDevice;
impl Device for TestDevice {
    fn id(&self) -> String {
        "test".into()
    }
    fn name(&self) -> String {
        "test".into()
    }
    fn has_capability(&self, _: DeviceCapability) -> bool {
        true
    }
    fn usb_id(&self) -> Option<(u32, u32)> {
        None
    }
    fn syspath(&self) -> Option<std::path::PathBuf> {
        None
    }
}
pub struct TestBackend;
pub struct TestKey {
    pub code: u32,
    pub state: KeyState,
}
pub struct TestButton {
    pub button: u32,
    pub state: ButtonState,
}
impl Event<TestBackend> for TestKey {
    fn time(&self) -> u64 {
        1000
    }
    fn device(&self) -> TestDevice {
        TestDevice
    }
}
impl Event<TestBackend> for TestButton {
    fn time(&self) -> u64 {
        1000
    }
    fn device(&self) -> TestDevice {
        TestDevice
    }
}
impl KeyboardKeyEvent<TestBackend> for TestKey {
    fn key_code(&self) -> Keycode {
        (self.code + 8).into()
    }
    fn state(&self) -> KeyState {
        self.state
    }
    fn count(&self) -> u32 {
        u32::from(self.state == KeyState::Pressed)
    }
}
impl PointerButtonEvent<TestBackend> for TestButton {
    fn button_code(&self) -> u32 {
        self.button
    }
    fn state(&self) -> ButtonState {
        self.state
    }
}
impl InputBackend for TestBackend {
    type Device = TestDevice;
    type KeyboardKeyEvent = TestKey;
    type PointerButtonEvent = TestButton;
    type PointerAxisEvent = UnusedEvent;
    type PointerMotionEvent = TestMotion;
    type PointerMotionAbsoluteEvent = TestAbsoluteMotion;
    type GestureSwipeBeginEvent = UnusedEvent;
    type GestureSwipeUpdateEvent = UnusedEvent;
    type GestureSwipeEndEvent = UnusedEvent;
    type GesturePinchBeginEvent = UnusedEvent;
    type GesturePinchUpdateEvent = UnusedEvent;
    type GesturePinchEndEvent = UnusedEvent;
    type GestureHoldBeginEvent = UnusedEvent;
    type GestureHoldEndEvent = UnusedEvent;
    type TouchDownEvent = UnusedEvent;
    type TouchUpEvent = UnusedEvent;
    type TouchMotionEvent = UnusedEvent;
    type TouchCancelEvent = UnusedEvent;
    type TouchFrameEvent = UnusedEvent;
    type TabletToolAxisEvent = UnusedEvent;
    type TabletToolProximityEvent = UnusedEvent;
    type TabletToolTipEvent = UnusedEvent;
    type TabletToolButtonEvent = UnusedEvent;
    type SwitchToggleEvent = UnusedEvent;
    type SpecialEvent = UnusedEvent;
}

/// Relative motion exercises the exact DRM input path without a physical seat.
pub struct TestMotion {
    pub dx: f64,
    pub dy: f64,
}
impl Event<TestBackend> for TestMotion {
    fn time(&self) -> u64 {
        1000
    }
    fn device(&self) -> TestDevice {
        TestDevice
    }
}
impl PointerMotionEvent<TestBackend> for TestMotion {
    fn delta_x(&self) -> f64 {
        self.dx
    }
    fn delta_y(&self) -> f64 {
        self.dy
    }
    fn delta_x_unaccel(&self) -> f64 {
        self.dx
    }
    fn delta_y_unaccel(&self) -> f64 {
        self.dy
    }
    fn delta(&self) -> smithay::utils::Point<f64, smithay::utils::Logical> {
        (self.dx, self.dy).into()
    }
    fn delta_unaccel(&self) -> smithay::utils::Point<f64, smithay::utils::Logical> {
        self.delta()
    }
}

/// Normalized coordinates exercise the production winit input path.
pub struct TestAbsoluteMotion {
    pub x: f64,
    pub y: f64,
}
impl Event<TestBackend> for TestAbsoluteMotion {
    fn time(&self) -> u64 {
        1000
    }
    fn device(&self) -> TestDevice {
        TestDevice
    }
}
impl AbsolutePositionEvent<TestBackend> for TestAbsoluteMotion {
    fn x(&self) -> f64 {
        self.x
    }
    fn y(&self) -> f64 {
        self.y
    }
    fn x_transformed(&self, width: i32) -> f64 {
        self.x * f64::from(width)
    }
    fn y_transformed(&self, height: i32) -> f64 {
        self.y * f64::from(height)
    }
}
impl PointerMotionAbsoluteEvent<TestBackend> for TestAbsoluteMotion {}
