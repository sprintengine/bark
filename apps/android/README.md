# Bark for Android

A floating button for dictating into any app. The phone records, a Bark server
on your computer turns the recording into text, and the words are typed into
the box that has the cursor. You keep your own keyboard.

It needs Android 13 or newer, and Tailscale on the phone and the computer.

## Setting it up

1. On the computer, open Bark's settings. Under Bark Server, turn on **Share
   with my devices** and set a pairing password. Bark Server on a Mac and the
   standalone `transcription-host` work too.
2. Install the app and open it. Type the computer's name, such as `mac-mini`,
   and the pairing password. When the server is not on port 48173, type the
   port as well: `mac-mini:9000`.
3. Allow the microphone.
4. Turn on Bark in Android's Accessibility settings. When Android says that the
   setting is restricted, open Bark's App info, tap the three dots, choose
   **Allow restricted settings**, and try again.

Tap the dog to start and tap it again to finish. Drag it to move it. Hold it to
throw a recording away, or to open Bark when nothing is recording.

When the computer does not answer, the recording is kept until you send it
again or throw it away. When the box that you dictated into is gone, the words
are copied instead.

## What it can see

The button is an accessibility service, because Android lets no other kind of
app type into another app's box while you keep your own keyboard. The service
asks for no window content and no events (`res/xml/bark_service.xml`), so it
cannot read the screen.

When you finish a dictation, it reads up to 1,000 characters on each side of
the cursor in the box that has it, so that the words fit in. It never reads a
password box. That text, the name of the app and the recording go to your
server and nowhere else.

The app sends nothing over plain HTTP unless the computer's address is one of
Tailscale's, which encrypts the traffic.

## Building it

It needs a JDK (17 or newer) and the Android SDK, with `ANDROID_HOME` set.

```sh
cd apps/android
./gradlew testDebugUnitTest lintDebug assembleDebug
adb install app/build/outputs/apk/debug/app-debug.apk
```

`RealHostTest` pairs with a running server and dictates to it. It runs only
when these are set:

```sh
BARK_HOST_URL=http://127.0.0.1:48173 BARK_HOST_PASSWORD=<the pairing password> \
  BARK_HOST_WAV=hello.wav ./gradlew testDebugUnitTest
```

The file is 16 kHz mono PCM16 and says "hello". The protocol is described in
[`PROTOCOL.md`](../../src-tauri/src/host/PROTOCOL.md).
