#!/usr/bin/env python3
"""Point the generated Android project at rDesk's real layout and theme.

`tauri android init` writes files under the gitignored `src-tauri/gen/android`
tree, so anything edited there is lost on a fresh checkout. This script (run
from `scripts/build-apk.sh`) rewrites them idempotently:

1. `MainActivity.kt` — `enableEdgeToEdge()` leaves the webview drawing under the
   status bar and the camera cutout, because neither Tauri nor Wry consumes the
   window insets. Applying the system-bar/cutout insets as padding moves the
   content below the cutout.

2. `themes.xml` — the generated theme is `Material3.DayNight`, which paints a
   light status bar and a white flash before the webview loads. rDesk is always
   dark, so pin the dark theme and the window background to `#18191e`.
"""

import pathlib
import sys

MAIN_ACTIVITY = """package com.rdesk.desktop

import android.os.Bundle
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)

    // Edge-to-edge lets the dark theme reach behind the system bars, but the
    // webview must not extend under the camera cutout or the status bar.
    // Neither Tauri nor Wry consumes the insets, so apply them as padding.
    val content = findViewById<android.view.View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
      insets
    }
  }
}
"""

THEMES = """<resources xmlns:tools="http://schemas.android.com/tools">
    <!-- rDesk is always dark: matching the webview background here stops the
         white flash and a light status bar before the frontend paints. -->
    <style name="Theme.rdesk" parent="Theme.Material3.Dark.NoActionBar">
        <item name="android:windowBackground">@color/rdesk_background</item>
        <item name="android:statusBarColor">@android:color/transparent</item>
        <item name="android:navigationBarColor">@android:color/transparent</item>
    </style>
</resources>
"""

COLORS = """<?xml version="1.0" encoding="utf-8"?>
<resources>
    <!-- Matches the `bg` custom property in src/styles.css. -->
    <color name="rdesk_background">#FF18191E</color>
    <color name="black">#FF000000</color>
    <color name="white">#FFFFFFFF</color>
</resources>
"""


def write(path: pathlib.Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content)
    print(f"patched {path}")


def main() -> int:
    if len(sys.argv) < 2:
        print("usage: patch-android-activity.py <gen/android>", file=sys.stderr)
        return 2

    android_dir = pathlib.Path(sys.argv[1])
    java = android_dir / "app/src/main/java/com/rdesk/desktop/MainActivity.kt"
    values = android_dir / "app/src/main/res/values"

    if not java.is_file():
        print(f"missing {java}", file=sys.stderr)
        return 1

    write(java, MAIN_ACTIVITY)
    write(values / "themes.xml", THEMES)
    write(values / "colors.xml", COLORS)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
