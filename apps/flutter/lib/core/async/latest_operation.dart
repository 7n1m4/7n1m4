// SPDX-License-Identifier: GPL-3.0-or-later
import 'dart:async';

class _Work<T> {
  _Work(this.generation, this.work, this.onStart, this.onResult, this.onError);

  final int generation;
  final Future<T> Function() work;
  final void Function(int gen)? onStart;
  final void Function(T value, int gen)? onResult;
  final void Function(Object error, StackTrace stack, int gen)? onError;
  final Completer<void> done = Completer<void>();
}

/// Runs asynchronous work with single-flight coalescing: only the newest
/// generation is allowed to publish a result or an error. A request arriving
/// while work is in flight replaces the queued work, so the latest request is
/// replayed once the running one ends. Disposal makes every late reply inert.
class LatestOperation<T> {
  LatestOperation({this.onBusyChange});

  /// Notified whenever [isBusy] flips. Deliberately silent on [dispose]: the
  /// owning widget is already gone at that point.
  final void Function(bool isBusy)? onBusyChange;

  int _generation = 0;
  int get generation => _generation;

  bool _disposed = false;
  bool get isActive => !_disposed;

  Future<void>? _running;
  int? _runningGeneration;
  _Work<T>? _queued;
  bool _busy = false;

  /// True while the in-flight work still belongs to the newest generation.
  bool get isBusy => _busy;

  void _syncBusy() {
    final next =
        !_disposed && _running != null && _runningGeneration == _generation;
    if (next != _busy) {
      _busy = next;
      onBusyChange?.call(next);
    }
  }

  /// Supersede in-flight work without scheduling a replacement. Used when a
  /// new query is typed but its debounced read has not fired yet.
  void invalidate() {
    if (_disposed) return;
    _generation++;
    final queued = _queued;
    if (queued != null && !queued.done.isCompleted) {
      queued.done.complete();
    }
    _queued = null;
    _syncBusy();
  }

  /// Execute [work], coalescing concurrent requests into one flight.
  Future<void> request(
    Future<T> Function() work, {
    void Function(int gen)? onStart,
    void Function(T value, int gen)? onResult,
    void Function(Object error, StackTrace stack, int gen)? onError,
  }) {
    if (_disposed) return Future<void>.value();
    final task = _Work<T>(++_generation, work, onStart, onResult, onError);
    final superseded = _queued;
    if (superseded != null && !superseded.done.isCompleted) {
      superseded.done.complete();
    }
    if (_running != null) {
      _queued = task;
      _syncBusy();
      return task.done.future;
    }
    return _run(task);
  }

  /// Run [action] only while [captured] is still the newest generation.
  void guard(int captured, void Function() action) {
    if (_disposed || captured != _generation) return;
    action();
  }

  void dispose() {
    if (_disposed) return;
    _disposed = true;
    if (_queued != null && !_queued!.done.isCompleted) {
      _queued!.done.complete();
    }
    _queued = null;
    _running = null;
    _runningGeneration = null;
    _busy = false;
  }

  Future<void> _run(_Work<T> task) async {
    _running = task.done.future;
    _runningGeneration = task.generation;
    _syncBusy();
    task.onStart?.call(task.generation);

    final gen = task.generation;
    T? value;
    Object? error;
    StackTrace? stack;
    try {
      value = await task.work();
    } catch (e, s) {
      error = e;
      stack = s;
    }

    if (!_disposed && gen == _generation) {
      if (error != null) {
        task.onError?.call(error, stack ?? StackTrace.empty, gen);
      } else {
        task.onResult?.call(value as T, gen);
      }
    }

    final queued = _queued;
    _queued = null;
    _running = null;
    _runningGeneration = null;
    if (!task.done.isCompleted) task.done.complete();
    if (!_disposed && queued != null) {
      await _run(queued);
    } else {
      _syncBusy();
    }
  }
}
