// SPDX-License-Identifier: MIT

// Client-local speech intent queue (airi-w17j). Port of the priority,
// ordering and cancellation half of
// the deleted packages/pipelines-audio/src/speech-pipeline.ts + priority.ts. Flutter is a
// single process: there is no BroadcastChannel bus and no daemon state here,
// ordered playback with optional bounded synthesis lookahead.

import 'dart:async';

import 'pcm_source.dart';

class _NotifyingAbortHandle extends AbortHandle {
  final Completer<void> _abortedSignal = Completer<void>();

  Future<void> get onAborted => _abortedSignal.future;

  @override
  void abort() {
    super.abort();
    if (!_abortedSignal.isCompleted) {
      _abortedSignal.complete();
    }
  }
}

enum SpeechPriority { critical, high, normal, low }

enum IntentBehavior { queue, interrupt, replace }

/// Mirrors `createPriorityResolver`: named levels map to fixed weights and a
/// numeric priority is used verbatim. Unknown/absent values are `normal`.
int resolveSpeechPriority(Object? priority) {
  if (priority == null) return 100;
  if (priority is num) return priority.round();
  if (priority is SpeechPriority) {
    return switch (priority) {
      SpeechPriority.critical => 300,
      SpeechPriority.high => 200,
      SpeechPriority.normal => 100,
      SpeechPriority.low => 0,
    };
  }
  if (priority is String) {
    return switch (priority) {
      'critical' => 300,
      'high' => 200,
      'normal' => 100,
      'low' => 0,
      _ => 100,
    };
  }
  return 100;
}

/// One queued unit of local speech. [abort] is shared with the PCM tap: once
/// aborted the remaining samples are drained as silence, never replaced with
/// fabricated audio.
class IntentState {
  IntentState({
    required this.intentId,
    required this.streamId,
    this.ownerId,
    required this.priority,
    required this.behavior,
    required this.createdAt,
    required this.abort,
    required this.text,
  });

  final String intentId;
  final String streamId;
  final String? ownerId;
  final int priority;
  final IntentBehavior behavior;
  final int createdAt;
  final AbortHandle abort;
  final String text;
  bool canceled = false;
  int _order = 0;
}

/// Legacy combined synthesis/playback call. Opaque sinks remain serialized;
/// use [SpeechPreparationSink] to opt into concurrent synthesis.
typedef SpeechSynthesisSink = Future<void> Function(String text,
    {AbortHandle? abort});

/// A prepared clip starts playback only when the queue invokes this closure.
typedef SpeechPlayback = Future<void> Function();

/// Synthesizes a clip without playing it. The queue invokes the returned
/// closure in strict order at most once; aborting [abort] must settle both
/// preparation and the closure so cancellation never waits on a hung engine.
typedef SpeechPreparationSink = Future<SpeechPlayback> Function(String text,
    {AbortHandle? abort});

/// Observable outcome of one playback slot. Times bracket playback, not
/// synthesis preparation. [aborted] records cancellation after playback began;
/// preparation cancellation/errors emit no receipt because playback never began.
class SpeechPlaybackReceipt {
  const SpeechPlaybackReceipt({
    required this.intentId,
    required this.text,
    required this.startedAt,
    required this.completedAt,
    required this.aborted,
  });

  final String intentId;
  final String text;
  final DateTime startedAt;
  final DateTime completedAt;
  final bool aborted;
}

class _PreparedIntent {
  final ready = Completer<void>();
  SpeechPlayback? play;
  Object? error;
}

/// Orders playback while optionally preparing upcoming clips concurrently.
/// Prepared sinks must not play until their returned closure is invoked, and
/// must honor the shared abort handle during both preparation and playback.
class SpeechIntentQueue {
  SpeechIntentQueue({
    required this.sink,
    this.onError,
    this.prepare,
    int maxConcurrentSynthesis = 3,
    this.onPlaybackReceipt,
    DateTime Function()? now,
  }) : maxConcurrentSynthesis = maxConcurrentSynthesis < 1 ? 1 : maxConcurrentSynthesis,
       _now = now ?? DateTime.now;

  SpeechIntentQueue.prepared({
    required SpeechPreparationSink prepare,
    int maxConcurrentSynthesis = 3,
    void Function(SpeechPlaybackReceipt receipt)? onPlaybackReceipt,
    void Function(Object error, IntentState intent)? onError,
    DateTime Function()? now,
  }) : this(
         sink: (text, {abort}) async => (await prepare(text, abort: abort))(),
         prepare: prepare,
         maxConcurrentSynthesis: maxConcurrentSynthesis,
         onPlaybackReceipt: onPlaybackReceipt,
         onError: onError,
         now: now,
       );

  final SpeechSynthesisSink sink;
  final SpeechPreparationSink? prepare;
  final int maxConcurrentSynthesis;
  final void Function(SpeechPlaybackReceipt receipt)? onPlaybackReceipt;
  final Map<IntentState, _PreparedIntent> _prepared = {};
  int _synthesizing = 0;
  Completer<void> _preparationChanged = Completer<void>();
  /// Reports synthesis failures instead of silently dropping a turn.
  final void Function(Object error, IntentState intent)? onError;
  final DateTime Function() _now;

  final Map<String, IntentState> _intents = <String, IntentState>{};
  final List<IntentState> _urgent = <IntentState>[];
  final List<IntentState> _pending = <IntentState>[];
  IntentState? _active;
  Future<void>? _running;
  bool _pumping = false;
  int _id = 0;

  static String _defaultId(String prefix) => '$prefix-${DateTime.now().microsecondsSinceEpoch}';

  /// Open an intent. With no active speech it starts immediately; `replace`
  /// always cancels active speech; `interrupt` does so only when the new
  /// priority is at least the active one. Everything else is queued.
  IntentState openIntent({
    required String text,
    String? intentId,
    String? streamId,
    String? ownerId,
    Object? priority,
    IntentBehavior behavior = IntentBehavior.queue,
  }) {
    final resolvedIntentId = intentId ?? _defaultId('intent-$_id');
    final existing = _intents[resolvedIntentId];
    if (existing != null) {
      // Abort and retire the superseded intent before overwriting the slot so
      // it can never be orphaned from cancelIntent/stopAll.
      _cancel(existing);
    }
    final intent = IntentState(
      intentId: resolvedIntentId,
      streamId: streamId ?? _defaultId('stream-$_id'),
      ownerId: ownerId,
      priority: resolveSpeechPriority(priority),
      behavior: behavior,
      createdAt: _now().millisecondsSinceEpoch,
      abort: _NotifyingAbortHandle(),
      text: text,
    );
    intent._order = _id++;
    _intents[intent.intentId] = intent;

    final active = _active ?? (_urgent.isNotEmpty ? _urgent.last : null);
    if (active == null && _pending.isEmpty) {
      _urgent.add(intent);
    } else if (behavior == IntentBehavior.replace ||
        (behavior == IntentBehavior.interrupt &&
            active != null &&
            intent.priority >= active.priority)) {
      // Cancel the resolved active intent, which may still be queued in
      // _urgent while the previous sink call is in flight.
      if (prepare != null && behavior == IntentBehavior.interrupt) {
        _intents.remove(intent.intentId);
        stopAll();
        _intents[intent.intentId] = intent;
      } else if (active != null) {
        _cancel(active);
      }
      // Jumps ahead of ordinary pending work, but still waits for the
      // current sink call to finish so synthesis stays serialized.
      _urgent.add(intent);
    } else {
      _pending.add(intent);
    }
    _lookAhead();
    _pump();
    return intent;
  }

  void cancelIntent(String intentId) {
    final intent = _intents[intentId];
    if (intent != null) _cancel(intent);
  }

  /// Legacy sinks cancel only active speech; prepared queues additionally
  /// abort and discard every speculative clip from the interrupted sequence.
  void interrupt() {
    if (prepare != null) {
      stopAll();
      return;
    }
    final active = _active ?? (_urgent.isNotEmpty ? _urgent.last : null);
    if (active != null) _cancel(active);
  }

  void stopAll() {
    for (final intent in _intents.values.toList()) {
      intent.canceled = true;
      intent.abort.abort();
    }
    _intents.clear();
    _urgent.clear();
    _pending.clear();
    _prepared.clear();
    _active = null;
  }

  void _cancel(IntentState intent) {
    if (intent.canceled) return;
    intent.canceled = true;
    intent.abort.abort();
    // A caller-supplied duplicate id may now point at a newer intent.
    if (identical(_intents[intent.intentId], intent)) {
      _intents.remove(intent.intentId);
    }
    _prepared.remove(intent);
    if (identical(_active, intent)) _active = null;
    _urgent.remove(intent);
    _pending.remove(intent);
  }

  void _lookAhead() {
    final prepare = this.prepare;
    if (prepare == null) return;
    _pending.sort(_compare);
    for (final intent in [if (_active != null) _active!, ..._urgent, ..._pending]) {
      if (_synthesizing >= maxConcurrentSynthesis ||
          _prepared.length >= maxConcurrentSynthesis + (_active == null ? 0 : 1)) {
        break;
      }
      if (intent.canceled || _prepared.containsKey(intent)) continue;
      final entry = _PreparedIntent();
      _prepared[intent] = entry;
      _synthesizing++;
      () async {
        try {
          final task = Future<SpeechPlayback>.sync(() => prepare(intent.text, abort: intent.abort));
          await Future.any<void>([
            task.then<void>((play) { entry.play = play; }, onError: (Object error) { entry.error = error; }),
            (intent.abort as _NotifyingAbortHandle).onAborted,
          ]);
        } finally {
          _synthesizing--;
          entry.ready.complete();
          _lookAhead();
          final changed = _preparationChanged;
          _preparationChanged = Completer<void>();
          changed.complete();
        }
      }();
    }
  }

  static int _compare(IntentState a, IntentState b) {
    final priority = b.priority.compareTo(a.priority);
    if (priority != 0) return priority;
    final created = a.createdAt.compareTo(b.createdAt);
    return created != 0 ? created : a._order.compareTo(b._order);
  }

  Future<void> _raceAbort(Future<void> task, IntentState intent) => Future.any<void>([
    task.then<void>((_) {}, onError: (Object error, StackTrace stack) {
      if (!intent.abort.isAborted) Error.throwWithStackTrace(error, stack);
    }),
    (intent.abort as _NotifyingAbortHandle).onAborted,
  ]);

  SpeechPlaybackReceipt _receipt(IntentState intent, DateTime startedAt) =>
      SpeechPlaybackReceipt(
        intentId: intent.intentId,
        text: intent.text,
        startedAt: startedAt,
        completedAt: _now(),
        aborted: intent.abort.isAborted || intent.canceled,
      );

  Future<void> _runPrepared(IntentState intent) async {
    _active = intent;
    DateTime? started;
    try {
      while (!_prepared.containsKey(intent) &&
          !intent.canceled &&
          !intent.abort.isAborted) {
        _lookAhead();
        if (_prepared.containsKey(intent)) break;
        await _raceAbort(_preparationChanged.future, intent);
      }
      if (intent.canceled || intent.abort.isAborted) return;
      final entry = _prepared[intent]!;
      await _raceAbort(entry.ready.future, intent);
      if (intent.canceled || intent.abort.isAborted) return;
      if (entry.error != null) throw entry.error!;
      started = _now();
      await _raceAbort(Future<void>.sync(entry.play!), intent);
    } catch (error) {
      if (!intent.canceled) onError?.call(error, intent);
    } finally {
      if (started != null) onPlaybackReceipt?.call(_receipt(intent, started));
      _prepared.remove(intent);
      if (identical(_active, intent)) _active = null;
      if (identical(_intents[intent.intentId], intent)) _intents.remove(intent.intentId);
      _lookAhead();
    }
  }

  void _pump() {
    if (_pumping) return;
    _pumping = true;
    () async {
      while (true) {
        final running = _running;
        if (running != null) {
          await running;
          _running = null;
        }
        IntentState? next;
        if (_urgent.isNotEmpty) {
          next = _urgent.removeAt(0);
        } else if (_pending.isNotEmpty) {
          _pending.sort(_compare);
          next = _pending.removeAt(0);
        }
        if (next == null) break;
        if (next.canceled) continue;
        _running = prepare == null ? _run(next) : _runPrepared(next);
      }
      _pumping = false;
    }();
  }

  Future<void> _run(IntentState intent) async {
    _active = intent;
    final started = _now();
    try {
      final sinkFuture = Future<void>.sync(
        () => sink(intent.text, abort: intent.abort),
      );
      final abort = intent.abort;
      if (abort is _NotifyingAbortHandle) {
        final race = Completer<void>();
        var abortedEarly = false;
        sinkFuture.then(
          (_) {
            if (!race.isCompleted) race.complete();
          },
          onError: (Object error, StackTrace stackTrace) {
            if (!race.isCompleted && !abortedEarly) {
              race.completeError(error, stackTrace);
            }
          },
        );
        if (abort.isAborted) {
          abortedEarly = true;
          if (!race.isCompleted) race.complete();
        } else {
          unawaited(
            abort.onAborted.then((_) {
              abortedEarly = true;
              if (!race.isCompleted) race.complete();
            }),
          );
        }
        await race.future;
      } else {
        await sinkFuture;
      }
    } catch (error) {
      // Never fake PCM on failure; surface it so a failed turn is not silent.
      onError?.call(error, intent);
    } finally {
      onPlaybackReceipt?.call(_receipt(intent, started));
      if (identical(_active, intent)) _active = null;
      // A caller-supplied duplicate id must not unregister the newer intent.
      if (identical(_intents[intent.intentId], intent)) {
        _intents.remove(intent.intentId);
      }
    }
  }
}
