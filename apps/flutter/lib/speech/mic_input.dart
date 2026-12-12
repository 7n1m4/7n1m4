// SPDX-License-Identifier: GPL-3.0-or-later

// Microphone INPUT seam for client-local STT. The daemon-side counterpart is
// `crates/anima-stt`: audio captured here is streamed to the daemon for
// transcription, so this interface is deliberately transport-agnostic (chunks
// of PCM, no plugin dependency). [NoopMicInput] is the default when no capture
// plugin is wired yet — it yields nothing and never requests permissions, so a
// build without a record plugin still compiles and runs.

import 'dart:async';
import 'dart:typed_data';

/// A chunk of captured microphone audio.
class MicChunk {
  const MicChunk({
    required this.pcm16Bytes,
    required this.sampleRate,
    this.channels = 1,
  });

  /// Interleaved signed 16-bit little-endian PCM.
  final Uint8List pcm16Bytes;
  final int sampleRate;
  final int channels;
}

/// A source of microphone audio for `crates/anima-stt`.
///
/// [start] begins capture and returns a stream of [MicChunk]s; [stop] ends it.
/// Implementations must not fabricate audio: a device that cannot capture emits
/// no chunks.
abstract class MicInput {
  /// Begin capture. The stream completes when [stop] is called or capture ends.
  Stream<MicChunk> start();

  /// Stop capture and release the device.
  Future<void> stop();
}

/// Default [MicInput] used when no capture plugin is wired. Emits nothing.
class NoopMicInput implements MicInput {
  const NoopMicInput();

  @override
  Stream<MicChunk> start() => const Stream<MicChunk>.empty();

  @override
  Future<void> stop() async {}
}
