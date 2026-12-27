# Trackpad Edge Gestures

A lightweight Rust system-tray utility for Windows Precision Touchpads. Designed for the **Lenovo LOQ**, but compatible with any Windows 10/11 device equipped with a Precision Touchpad.

Control system volume, screen brightness, and video playback by sliding your finger along the edges of your trackpad.

Features automatic cursor freezing and native Windows OSD popups for volume and brightness adjustments.

## Features

- **Volume Control** – Adjust system volume using the right edge.
- **Brightness Control** – Adjust screen brightness using the left edge.
- **Video Scrubbing** – Navigate video playback using the top edge.
- **Native Windows OSD** – Displays built-in volume and brightness indicators.
- **Smart Cursor Handling** – Automatically freezes cursor movement during edge gestures.
- **Multi-touch Awareness** – Yields control to native Windows gestures when additional fingers are detected.
- **Live Configuration Reloading** – Apply configuration changes without restarting.
- **System Tray Integration** – Manage gestures directly from the Windows system tray.
- **Lightweight** – Built with Rust for minimal resource usage.

## Default Edge Mappings

| Trackpad Edge | Gesture | Action |
|:---:|:---:|---|
| **Right** | Slide Up / Down | System Volume |
| **Left** | Slide Up / Down | Screen Brightness |
| **Top** | Slide Left / Right | Video Scrubbing |

### Video Scrubbing Modes

The top edge supports multiple input modes:

| Mode | Description |
|---|---|
| `arrows` | Sends Left / Right arrow keys (default) |
| `j_l` | Sends J / L keys |
| `media_track` | Media track navigation |
| `hscroll` | Horizontal scrolling |

## Smart Cursor & Multi-touch Handling

Edge gestures are activated only when a single finger **starts inside an edge zone** and moves along that edge.

The utility automatically yields control to Windows when:

- A gesture starts in the center of the trackpad.
- A finger swipes inward from an edge.
- A second finger is detected.
- A gesture does not match the configured edge movement.

This ensures normal cursor movement and native Windows multi-finger gestures continue working as expected.

## Running

### Normal Mode

Launch the application in the background without a console window:

```powershell
.\target\release\trackpad-edge.exe
```

### Inspect / Debug Mode

Run the application with live diagnostic output:

```powershell
.\target\release\trackpad-edge.exe --inspect | Out-Host
```

Inspect mode displays:

- Raw normalized `(x, y)` trackpad coordinates.
- Gesture detection transitions.
- Live tracking information for debugging.

## System Tray Menu

Right-click the application icon in the Windows system tray to access:

| Option | Description |
|---|---|
| **Enabled** | Pause or resume edge gestures. |
| **Open config.toml** | Open the configuration file in your default editor. |
| **Reload Config** | Apply configuration changes without restarting. |
| **Start with Windows** | Toggle automatic startup on login. |
| **Exit** | Cleanly unhook and exit the application. |

You can also **double-click the tray icon** to toggle gesture functionality.

## Configuration

The application uses a `config.toml` file to manage its settings.

1. Right-click the system tray icon.
2. Select **Open config.toml**.
3. Modify your preferred settings.
4. Save the file.
5. Select **Reload Config** to apply changes immediately.

No restart required.
