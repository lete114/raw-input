
# raw-input

**raw-input** is a lightweight, high-performance cross-platform Rust library designed to capture and simulate global input events (keyboard and mouse). It is ideal for building global hotkey managers, input monitors, automation scripts, and accessibility tools.

> **Acknowledgments:** This project is inspired by [Narsil/rdev](https://github.com/Narsil/rdev) (originally by [Narsil](https://github.com/Narsil)) and its fork by [rustdesk-org/rdev](https://github.com/rustdesk-org/rdev). Standing on the shoulders of giants, `raw-input` aims to provide modern features such as status-based subscription management, alongside a more flexible and ergonomic API design for a superior developer experience.

## ✨ Features

* **Global Event Listening**: Capture system-wide keyboard, mouse movement, clicks, and scroll events without requiring window focus.
* **Subscription Management**: Each listener returns a `SubscriptionHandle` that allows you to **Pause**, **Resume**, or **Unsubscribe** at runtime.
* **Input Interception (Grab)**: Intercept and optionally block specific input events from reaching other applications.
* **Input Simulation**: Inject physical-level keyboard and mouse events, supporting both relative movement and absolute screen coordinates.
* **Display Utilities**: Query monitor information, physical resolutions, and DPI scale factors.
* **Thread-Safe**: Designed with `DashMap` and atomic operations for safe multi-threaded usage.

## 🚀 Quick Start

Install this to your `Cargo.toml`:

```bash
cargo add raw-input
```

### Basic Example: Monitoring Global Input

```rust
use std::thread;
use std::time::Duration;

use raw_input::{Core, Listen, Event};

fn main() {
    // 1. Start the core engine in a background thread 
    // (Crucial for processing Windows message loops)
    thread::spawn(|| {
        Core::start().expect("Failed to start raw-input core");
    });

    // 2. Subscribe to global events
    Listen::start();
    let handle = Listen::subscribe(|event| {
        match event {
            Event::KeyDown { key } => println!("Key pressed: {:?}", key),
            Event::MouseMove { delta } => println!("Mouse moved by: {}, {}", delta.x, delta.y),
            _ => {},
        }
    });

    // 3. Manage the subscription lifecycle
    thread::sleep(Duration::from_secs(5));
    handle.pause();    // Stop receiving events temporarily

    thread::sleep(Duration::from_secs(2));
    handle.resume();   // Start receiving events again

    thread::sleep(Duration::from_secs(2));
    handle.unsubscribe(); // Permanently remove the listener
    Listen::stop(); // Stop Listen
    Core::stop()
}
```

## 🛠 Core Modules

| Module | Description |
| --- | --- |
| **`Core`** | The underlying driver. Manages low-level hooks and the OS event loop. |
| **`Listen`** | The primary interface for subscribing to global input events. |
| **`Simulate`** | Provides tools to programmatically synthesize keyboard and mouse input. |
| **`Grab`** | Allows exclusive access to inputs by blocking them for other applications. |
| **`Display`** | Utilities for monitor enumeration and coordinate mapping. |

## 📦 Optional Features

* `serialize`: Enables `serde` support (Serialize/Deserialize) for event structures like `Event`, `Key`, and `Point`.

## 🖥 Platform Support

| OS | Status | Notes |
| --- | --- | --- |
| **Windows** | ✅ Supported | Implemented via `SetWindowsHookEx` and `Raw Input` API. |
| **macOS** | ✅ Supported | Will be based on `CGEventTap`. |
| **Linux** | 🚧 Planned | Will be based on `XRecord` or `evdev`. |

## 🪟 Windows Interoperability

On Windows, `Listen` and `Grab` use the low-level hooks `WH_MOUSE_LL` and
`WH_KEYBOARD_LL`. `Grab` blocks an event by returning a non-zero value from the
hook callback. Raw Input is read-only and is used only for high-frequency mouse
movement in this library; it cannot be used to intercept keyboard events.

### Keyboard Raw Input conflict

Windows does not call a process's `WH_KEYBOARD_LL` hook while a window owned by
that process is in the foreground and the process has keyboard Raw Input
registered (`usUsagePage == 0x01`, `usUsage == 0x06`). `raw-input` does not
register keyboard Raw Input; a library or framework in the same process may do
so to receive device-level keyboard events.

The symptoms are:

- `Core::start()`, `Listen::start()`, and `Grab::start()` report success.
- Mouse listening continues to work.
- Keyboard listening and grabbing receive no events while the registering window
  is in the foreground.

This usually needs attention only when an application combines `raw-input` with
another component that registers keyboard Raw Input and still needs global
keyboard listening or grabbing. If `keyboard_raw_input_conflict()` returns
`None`, there is nothing to change.

`Core::start()` detects an existing keyboard Raw Input registration and returns
`CoreError::WindowsKeyboardRawInputConflict` with the target `hwnd` and, when
available, its window class name. `Listen::start()` and `Grab::start()` emit a
`log::warn!` warning because their signatures cannot return an error. If the
core is started before the other component registers keyboard Raw Input, query
the state after that component is initialized:

```rust
if let Some(conflict) = raw_input::keyboard_raw_input_conflict()
    .expect("query keyboard Raw Input")
{
    eprintln!("keyboard Raw Input conflict: {conflict}");
}
```

### Handling the conflict

**1. Avoid registering keyboard Raw Input when device-level keyboard events are
not needed.** If the component that registers keyboard Raw Input has an option
to disable device-level events, prefer using it: removing the registration
avoids temporarily changing it. If that option also removes mouse Raw Input,
start `raw-input`'s core afterwards so it registers its own mouse Raw Input.

**2. Temporarily release keyboard Raw Input.** This is explicit opt-in and is
the appropriate choice when the other component still needs device-level
keyboard events:

```rust
let _guard = raw_input::KeyboardRawInputGuard::release()
    .expect("release keyboard Raw Input");
// Keep the guard alive for as long as keyboard hooks must work.
// Keyboard Raw Input is restored when the guard is dropped.
```

The guard only touches keyboard Raw Input; mouse registrations are preserved.
While it is alive, components in the same process will not receive device-level
keyboard events. Dropping the guard restores the registrations it captured.

To restore immediately and handle restoration errors, call `restore()`:

```rust
let guard = raw_input::KeyboardRawInputGuard::release()
    .expect("release keyboard Raw Input");

// Use keyboard hooks while the guard is alive.

guard.restore().expect("restore keyboard Raw Input");
```

`restore()` consumes the guard. If it is not called, `Drop` remains the fallback
and reports restoration errors with `log::error!` instead of returning them. If
the target window has been destroyed, restoration is skipped and an error is
reported instead of panicking. Calling `release()` when no keyboard registration
exists is a successful no-op. If keyboard Raw Input is registered again while
the guard is alive, the conflict reappears and the guard's eventual restoration
may overwrite that newer registration.

Library diagnostics use the `log` crate. Startup warnings use `log::warn!`, and
`Drop` restoration failures use `log::error!`. Install a logger in the host
application to see these messages.

### Cross-platform code

The API is available on every platform and therefore needs no conditional
compilation. Only Windows performs the Raw Input queries and registration
changes. On macOS, Linux, and other platforms none of these operations executes any
system calls: `keyboard_raw_input_conflict()` immediately returns `Ok(None)`,
and `KeyboardRawInputGuard::release()` returns a guard whose `restore()` returns
`Ok(())` and whose drop does nothing. No equivalent action is needed there
because the conflict is specific to Windows low-level hooks and Raw Input.

### Limitations

- A non-conforming third-party hook can interfere with or bypass this library's
  hook.
- Low-level hook interception can be bypassed by other software; `Grab` is not a
  security boundary.
- Registering keyboard Raw Input again later makes the conflict recur.
- Raw Input is read-only and is not used as an interception mechanism.
