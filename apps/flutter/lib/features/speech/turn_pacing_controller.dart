// SPDX-License-Identifier: MIT

// Live chat-turn wiring for the pure pacing core in `pacing_decisions.dart`.
// Mirrors the deleted TS observable contract in
// `packages/stage-ui/src/composables/use-turn-pacing.ts` (web-death C3,
// `f40c2d277`; startTurn gates), `libs/pacing/turn-pacing-coordinator.ts`
// (deadline from dispatch, arm / cancel / settle) and
// `libs/pacing/pacing-playback-bridge.ts` (phrase resolution, bounded
// synthesis, no overlap with the answer). No audio cache
// and no reasoning channel exist on this client yet, so every opportunity is
// an uncached preparation bounded by the selection's prepare budget; a
// failed preparation settles the turn's pacing instead of retrying, because
// the pure core exposes no cache-miss rollback (TS `notifyCacheMiss` does).
// The TS dynamic-aside / needle paths have no Flutter counterpart and stay
// out of scope here.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import '../../speech/pcm_player.dart';
import '../../speech/pcm_source.dart';
import '../../speech/wav_pcm_source.dart';
import 'pacing_decisions.dart';

/// Synthesize one filler phrase to playable PCM16 bytes. Returns null when
/// the provider answered without usable audio.
typedef FillerSynthesizer =
    Future<(List<int> pcm16, int sampleRate)?> Function(String text);

/// Play one filler clip. The returned future completes when playback ends.
/// Aborting [abort] must stop playback promptly.
typedef FillerPlayer =
    Future<void> Function(List<int> pcm16, int sampleRate, AbortHandle abort);

Map<String, dynamic>? _asMap(Object? value) =>
    value is Map<String, dynamic> ? value : null;

double? _asDouble(Object? value) => value is num ? value.toDouble() : null;

ThinkingFillerCategory _categoryFromWire(Object? value) => switch (value) {
  'analytical' => ThinkingFillerCategory.analytical,
  'memory' => ThinkingFillerCategory.memory,
  'emotional' => ThinkingFillerCategory.emotional,
  'uncertain' => ThinkingFillerCategory.uncertain,
  _ => ThinkingFillerCategory.generic,
};

/// Parse the card-owned pacing config (`extensions.airi.acting.pacing`) plus
/// an optional speech-settings provider/voice selection into the pure core's
/// [PacingPolicy]. Missing or malformed pieces degrade to the documented
/// defaults; a disabled or filler-less policy is returned as-is and the
/// controller gates on it. Mirrors the TS policy assembly in
/// `use-turn-pacing.ts:109-127` restricted to the fields this core consults.
typedef ParsedPacingConfig =
    ({PacingPolicy policy, String? providerId, String? voice, String? model});

ParsedPacingConfig parsePacingConfig(
  Map<String, dynamic>? cardDocument,
  Map<String, dynamic>? speechSettings,
) {
  final doc = _asMap(cardDocument?['data']) ?? cardDocument;
  final airi = _asMap(_asMap(doc?['extensions'])?['airi']);
  final pacing = _asMap(_asMap(airi?['acting'])?['pacing']);

  final fillers = <ThinkingFiller>[];
  final rawFillers = pacing?['fillers'];
  if (rawFillers is List) {
    for (final raw in rawFillers) {
      final filler = _asMap(raw);
      final text = filler?['text'];
      if (filler == null || text is! String || text.trim().isEmpty) continue;
      fillers.add(
        ThinkingFiller(
          text: text.trim(),
          category: _categoryFromWire(filler['category']),
          enabled: filler['enabled'] == true,
        ),
      );
    }
  }

  final provider = speechSettings?['activeProvider'];
  final voice = speechSettings?['voice'];
  final model = speechSettings?['activeModel'];
  return (
    policy: PacingPolicy(
      enabled: pacing?['enabled'] == true,
      armMinMs: _asDouble(pacing?['armMinMs']),
      armMaxMs: _asDouble(pacing?['armMaxMs']),
      categoryThreshold: _asDouble(pacing?['categoryThreshold']),
      kFast: _asDouble(pacing?['kFast']),
      maxFillersPerTurn: _asDouble(pacing?['maxFillersPerTurn']),
      pacingIntervalMs: _asDouble(pacing?['pacingIntervalMs']),
      fillers: fillers,
      maxFillerSynthesisBudgetMs: _asDouble(
        pacing?['maxFillerSynthesisBudgetMs'],
      ),
      maxSynthesisBudgetMs: _asDouble(pacing?['maxSynthesisBudgetMs']),
    ),
    providerId: provider is String && provider.isNotEmpty ? provider : null,
    voice: voice is String && voice.isNotEmpty ? voice : null,
    model: model is String && model.isNotEmpty ? model : null,
  );
}

/// Production filler synthesis through the daemon's `speech.synthesize` verb,
/// decoded the same way the speech playground decodes replies (a RIFF/WAVE
/// reply becomes PCM16; anything else is raw PCM16 at 24 kHz).
FillerSynthesizer daemonFillerSynthesizer(
  Future<Map<String, dynamic>> Function({
    required String providerId,
    required String text,
    String? voice,
    String? model,
  })
  synthesize,
  String providerId,
  String? voice,
  String? model,
) {
  return (text) async {
    final reply = await synthesize(
      providerId: providerId,
      text: text,
      voice: voice,
      model: model,
    );
    final encoded = reply['audio'];
    if (encoded is! String || encoded.isEmpty) return null;
    final bytes = base64Decode(encoded);
    if (bytes.isEmpty) return null;
    return WavPcmSource.forPlayback(bytes);
  };
}

/// Production filler playback through [PcmPlayer]. [AbortHandle] has no
/// future, so poll it on a short timer and stop the player when it fires;
/// the in-flight `play` future then completes and the caller disarms.
FillerPlayer pcmFillerPlayer(PcmPlayer player) {
  return (pcm16, sampleRate, abort) async {
    if (abort.isAborted) return;
    final watcher = Timer.periodic(const Duration(milliseconds: 50), (timer) {
      if (abort.isAborted) {
        timer.cancel();
        unawaited(player.stop());
      }
    });
    try {
      await player.playToEnd(
        pcm16 is Uint8List ? pcm16 : Uint8List.fromList(pcm16),
        sampleRate: sampleRate,
      );
    } finally {
      watcher.cancel();
    }
  };
}

/// Default upper bound for one filler clip's playback before the controller
/// aborts the device and releases any deferred answer.
const Duration defaultFillerPlaybackTimeout = Duration(seconds: 10);

/// Resolve a filler's spoken text with category alignment: prefer the
/// selection's own index if enabled/matching/non-blank, then any enabled
/// non-blank filler in the committed [FillerSelection.category], then
/// [ThinkingFillerCategory.generic], and only then any remaining enabled
/// non-blank filler.
String? resolveFillerText(
  List<ThinkingFiller> fillers,
  FillerSelection selection,
) {
  final index = selection.fillerIndex;
  if (index != null && index >= 0 && index < fillers.length) {
    final filler = fillers[index];
    if (filler.enabled && filler.category == selection.category) {
      final text = filler.text.trim();
      if (text.isNotEmpty) return text;
    }
  }
  String? firstFor(ThinkingFillerCategory category) {
    for (final filler in fillers) {
      if (filler.enabled && filler.category == category) {
        final text = filler.text.trim();
        if (text.isNotEmpty) return text;
      }
    }
    return null;
  }

  final byCategory = firstFor(selection.category);
  if (byCategory != null) return byCategory;
  if (selection.category != ThinkingFillerCategory.generic) {
    final generic = firstFor(ThinkingFillerCategory.generic);
    if (generic != null) return generic;
  }
  for (final filler in fillers) {
    if (filler.enabled) {
      final text = filler.text.trim();
      if (text.isNotEmpty) return text;
    }
  }
  return null;
}

/// Drives one chat turn's thinking fillers through the pure [TurnPacing]
/// core: start on send, arm at the core's deadlines, cancel an armed filler
/// when the first answer token arrives, and never queue a filler behind or
/// over the answer's own speech. One controller owns one turn at a time;
/// starting a new turn cancels the previous one (TS `startTurn` semantics).
final class TurnPacingController {
  TurnPacingController({
    required FillerSynthesizer synthesize,
    required FillerPlayer play,
    int Function()? nowMs,
    Timer Function(Duration, void Function())? scheduleTimer,
    Duration maxPlaybackDuration = defaultFillerPlaybackTimeout,
  }) :
       // ignore: prefer_initializing_formals — public seam names stay readable.
       _synthesize = synthesize,
       // ignore: prefer_initializing_formals
       _play = play,
       _nowMs = nowMs ?? (() => DateTime.now().millisecondsSinceEpoch),
       _scheduleTimer =
           scheduleTimer ??
           ((duration, callback) => Timer(duration, callback)),
       // ignore: prefer_initializing_formals — public seam names stay readable.
       _maxPlaybackDuration = maxPlaybackDuration;

  final FillerSynthesizer _synthesize;
  final FillerPlayer _play;
  final int Function() _nowMs;
  final Timer Function(Duration, void Function()) _scheduleTimer;
  final Duration _maxPlaybackDuration;

  TurnPacing? _turn;
  TtftWindow? _ttft;
  Timer? _timer;
  Timer? _playbackTimer;
  int _generation = 0;
  AbortHandle? _activeAbort;
  void Function()? _pendingAnswerRelease;
  bool _disposed = false;

  /// True while a filler clip is actually playing. Tracks the play future
  /// itself, not the core phase: `settle()` at terminal moves the phase
  /// even while the clip is still sounding (TS HANDOFF).
  bool _playing = false;
  bool get fillerPlaying => _playing;

  /// True while a turn is armed and waiting for preparation/playback.
  bool get hasActiveTurn => _turn != null;

  /// Start pacing for a new turn. A null/disabled/filler-less policy, or a
  /// missing synthesis provider, leaves the turn unpaced (TS startTurn
  /// gates). [onAnswerReady] fires once when the answer closes pacing
  /// (first token, terminal, cancel or failure) so the caller can release a
  /// deferred answer utterance.
  void startTurn({
    required PacingPolicy policy,
    required TtftWindow ttft,
    required String? providerId,
    required String? voice,
    void Function()? onAnswerReady,
  }) {
    // A new turn supersedes any previous one and releases its answer gate.
    cancelTurn(releaseAnswer: true);
    _disposed = false;
    if (!policy.enabled || providerId == null || providerId.isEmpty) return;
    final fillers = policy.fillers ?? const <ThinkingFiller>[];
    if (!fillers.any((f) => f.enabled && f.text.trim().isNotEmpty)) return;

    final generation = ++_generation;
    final t0 = _nowMs();
    final turn = TurnPacing(policy, ttft, t0);
    _turn = turn;
    _ttft = ttft;
    _fillers = fillers;
    _pendingAnswerRelease = onAnswerReady;

    if (turn.deadline.isDisabled) {
      // Ultra-fast provider: no initial opportunity, first interval only.
      final eligible = turn.nextEligibleAtMs;
      if (eligible != null) {
        _scheduleAt(generation, eligible, () => _onInterval(generation));
      }
      return;
    }
    final delay = turn.deadline.afterMs!;
    _scheduleAt(
      generation,
      saturatingAddU64(t0, delay),
      () => _onInitial(generation),
    );
  }

  void _scheduleAt(int generation, int atMs, void Function() callback) {
    final delay = atMs - _nowMs();
    _timer?.cancel();
    _timer = _scheduleTimer(Duration(milliseconds: delay < 0 ? 0 : delay), () {
      if (_disposed || generation != _generation) return;
      callback();
    });
  }

  void _onInitial(int generation) {
    final turn = _turn;
    if (turn == null || turn.phase != PacingPhase.staging) return;
    final selection = turn.armOpportunity(_nowMs(), Opportunity.initial);
    if (selection == null) {
      // The core refused (budget/caps/deadline): schedule the interval
      // opportunity it exposes, if any, and stay silent until then.
      _scheduleInterval(generation);
      return;
    }
    unawaited(_prepareAndPlay(generation, selection));
  }

  void _onInterval(int generation) {
    final turn = _turn;
    if (turn == null || turn.phase != PacingPhase.staging) return;
    final selection = turn.armOpportunity(_nowMs(), Opportunity.interval);
    if (selection == null) return;
    unawaited(_prepareAndPlay(generation, selection));
  }

  void _scheduleInterval(int generation) {
    final turn = _turn;
    if (turn == null) return;
    turn.skipInitial(_nowMs());
    final eligible = turn.nextEligibleAtMs;
    if (eligible == null) return;
    _scheduleAt(generation, eligible, () => _onInterval(generation));
  }

  Future<void> _prepareAndPlay(int generation, FillerSelection selection) async {
    final turn = _turn;
    if (turn == null) return;
    // The policy's filler list lives inside the core; resolve through the
    // selection index first, then the TS fallback chain.
    final text = _resolveText(_fillers, selection);
    if (text == null) {
      _settleAfterFailedPrepare(generation);
      return;
    }

    final abort = AbortHandle();
    _activeAbort = abort;
    final prepared = await _synthesizeBudgeted(text, selection, abort);
    if (prepared == null) {
      abort.abort();
      _settleAfterFailedPrepare(generation);
      return;
    }
    // Cancelled (answer/cancel/dispose) while preparing: never play. The
    // generation and phase checks also catch a superseding startTurn.
    if (_disposed || generation != _generation || abort.isAborted) return;
    if (_turn == null || _turn!.phase != PacingPhase.fillerArmed) return;

    final (pcm, sampleRate) = prepared;
    _turn!.fire(_nowMs());
    _playing = true;
    var played = false;
    try {
      played = await _playBounded(pcm, sampleRate, abort);
    } on Object {
      played = false;
    } finally {
      if (!_disposed && generation == _generation) {
        _playing = false;
        if (identical(_activeAbort, abort)) _activeAbort = null;
      }
    }
    if (_disposed || generation != _generation) return;
    if (!played) {
      abort.abort();
      turn.settle(_nowMs());
      _releaseAnswer();
      return;
    }
    if (turn.disarm(_nowMs()) != DisarmOutcome.rearmed) {
      _releaseAnswer();
    } else {
      final eligible = turn.nextEligibleAtMs;
      if (eligible != null) {
        _scheduleAt(generation, eligible, () => _onInterval(generation));
      }
    }
  }

  Future<bool> _playBounded(
    List<int> pcm,
    int sampleRate,
    AbortHandle abort,
  ) async {
    Future<bool> playFuture;
    try {
      playFuture = _play(pcm, sampleRate, abort).then<bool>(
        (_) => true,
        onError: (Object _) => false,
      );
    } on Object {
      return false;
    }
    if (_maxPlaybackDuration <= Duration.zero) {
      return playFuture;
    }
    var timedOut = false;
    final deadline = Completer<void>();
    final timer = _scheduleTimer(_maxPlaybackDuration, () {
      timedOut = true;
      abort.abort();
      if (!deadline.isCompleted) deadline.complete();
    });
    _playbackTimer?.cancel();
    _playbackTimer = timer;
    try {
      final ok = await Future.any<bool>(<Future<bool>>[
        playFuture,
        deadline.future.then((_) => false),
      ]);
      if (timedOut) return false;
      return ok;
    } finally {
      timer.cancel();
      if (identical(_playbackTimer, timer)) {
        _playbackTimer = null;
      }
    }
  }

  List<ThinkingFiller> _fillers = const <ThinkingFiller>[];

  String? _resolveText(
    List<ThinkingFiller> fillers,
    FillerSelection selection,
  ) => resolveFillerText(fillers, selection);

  Future<(List<int>, int)?> _synthesizeBudgeted(
    String text,
    FillerSelection selection,
    AbortHandle abort,
  ) async {
    if (selection.maxPrepareMs <= 0) {
      try {
        return await _synthesize(text);
      } on Object {
        return null;
      }
    }
    var timedOut = false;
    final budget = Completer<void>();
    final budgetTimer = _scheduleTimer(
      Duration(milliseconds: selection.maxPrepareMs),
      () {
        timedOut = true;
        abort.abort();
        if (!budget.isCompleted) budget.complete();
      },
    );
    try {
      final result =
          await Future.any<(List<int>, int)?>(<Future<(List<int>, int)?>>[
            _synthesize(text).then<(List<int>, int)?>(
              (value) => value,
              onError: (_) => null,
            ),
            budget.future.then((_) => null),
          ]);
      if (timedOut || abort.isAborted) return null;
      return result;
    } finally {
      budgetTimer.cancel();
    }
  }

  void _settleAfterFailedPrepare(int generation) {
    if (_disposed || generation != _generation) return;
    _activeAbort = null;
    final turn = _turn;
    if (turn == null || turn.phase != PacingPhase.fillerArmed) return;
    // The pure core has no cache-miss rollback (TS notifyCacheMiss reopens
    // staging); settle this turn's pacing honestly instead of faking a
    // retry the core cannot honor, and release any deferred answer.
    turn.settle(_nowMs());
    _releaseAnswer();
  }

  /// First usable answer content arrived: close pacing. An armed (not yet
  /// playing) filler is aborted; a playing filler finishes (TS queues the
  /// answer behind it, released when playback ends). Idempotent per turn.
  void onAnswer() {
    final turn = _turn;
    if (turn == null) return;
    final outcome = turn.onAnswer(_nowMs());
    _timer?.cancel();
    _timer = null;
    if (outcome != null) {
      _activeAbort?.abort();
      _releaseAnswer();
    }
    // Playing filler: the answer release happens at playback end.
  }

  /// Terminal frame: settle without a cancellation outcome (TS
  /// onAssistantEnd cancels an armed filler silently).
  void onAssistantEnd() {
    final turn = _turn;
    if (turn == null) return;
    final wasArmed = turn.phase == PacingPhase.fillerArmed;
    turn.settle(_nowMs());
    _timer?.cancel();
    _timer = null;
    if (wasArmed) {
      _activeAbort?.abort();
      _releaseAnswer();
    }
  }

  /// User cancel / inference error / send failure: disarm any armed filler.
  void cancelTurn({bool releaseAnswer = true}) {
    _generation++;
    _timer?.cancel();
    _timer = null;
    _playbackTimer?.cancel();
    _playbackTimer = null;
    final turn = _turn;
    _activeAbort?.abort();
    _activeAbort = null;
    if (turn != null) {
      turn.cancel(CancelReason.invalidated, _nowMs());
    }
    _turn = null;
    _ttft = null;
    _fillers = const <ThinkingFiller>[];
    _playing = false;
    if (releaseAnswer) {
      _releaseAnswer();
    } else {
      _pendingAnswerRelease = null;
    }
  }

  /// Record a successful time-to-first-token sample for deadline
  /// calibration (TS records ttftMs at answer-literal/settle).
  void recordTtft(double ttftMs) {
    _ttft?.push(ttftMs);
  }

  void _releaseAnswer() {
    final release = _pendingAnswerRelease;
    _pendingAnswerRelease = null;
    release?.call();
  }

  /// Whether an answer utterance must wait for the playing filler to end.
  bool get answerBlockedByFiller => fillerPlaying;

  /// Dispose: disarm everything; no callback fires after dispose.
  void dispose() {
    _disposed = true;
    _playing = false;
    _generation++;
    _timer?.cancel();
    _timer = null;
    _playbackTimer?.cancel();
    _playbackTimer = null;
    _activeAbort?.abort();
    _activeAbort = null;
    _turn = null;
    _ttft = null;
    _fillers = const <ThinkingFiller>[];
    _pendingAnswerRelease = null;
  }
}
