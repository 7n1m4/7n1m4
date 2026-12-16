// SPDX-License-Identifier: MIT
// W257: branch 70 (!mounted return in _onFrame) + level->scale/label mappings.

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/ui/lipsync_renderer.dart';

/// A stream whose [emit] invokes the captured listener even after the
/// subscription was cancelled. This models a frame already in flight when
/// the widget is disposed (the race the `!mounted` guard exists for) —
/// a well-behaved StreamController would simply drop it on cancel and
/// never exercise that guard.
class _ManualStream extends Stream<LipSyncRmsData> {
  void Function(LipSyncRmsData)? _onData;

  void emit(LipSyncRmsData frame) => _onData?.call(frame);

  @override
  StreamSubscription<LipSyncRmsData> listen(
    void Function(LipSyncRmsData event)? onData, {
    Function? onError,
    void Function()? onDone,
    bool? cancelOnError,
  }) {
    _onData = onData;
    return _ManualSubscription();
  }
}

class _ManualSubscription implements StreamSubscription<LipSyncRmsData> {
  bool _paused = false;
  final Completer<void> _done = Completer<void>();

  @override
  Future<void> cancel() {
    if (!_done.isCompleted) _done.complete();
    return _done.future;
  }

  @override
  void onData(void Function(LipSyncRmsData)? handleData) {}
  @override
  void onError(Function? handleError) {}
  @override
  void onDone(void Function()? handleDone) {}
  @override
  void pause([Future<void>? resumeSignal]) => _paused = true;
  @override
  void resume() => _paused = false;
  @override
  bool get isPaused => _paused;
  @override
  Future<E> asFuture<E>([E? futureValue]) =>
      _done.future.then((_) => futureValue as E);
}

LipSyncRmsData _frame(double level, int seq) => LipSyncRmsData(
      actorId: 'pet-2',
      level: level,
      seq: seq,
      tsMs: 1700000001000 + seq,
    );

Widget _app(Widget child) =>
    MaterialApp(home: Scaffold(body: Center(child: child)));

double _scale(WidgetTester tester) =>
    tester.widget<AnimatedScale>(find.byKey(const Key('lip-sync-pet'))).scale;

void main() {
  testWidgets('level maps to scale and label (0, 0.5, 1)', (tester) async {
    final controller = StreamController<LipSyncRmsData>();
    addTearDown(controller.close);

    await tester.pumpWidget(
        _app(LipSyncRenderer(frames: controller.stream)));
    await tester.pump();
    expect(_scale(tester), 1.0);
    expect(find.textContaining('No lip-sync frames'), findsOneWidget);

    for (final (level, seq) in [(0.0, 0), (0.5, 1), (1.0, 2)]) {
      controller.add(_frame(level, seq));
      await tester.pumpAndSettle();
      expect(_scale(tester), closeTo(1.0 + 0.7 * level, 1e-9),
          reason: 'level $level');
      expect(
        find.textContaining(
            'pet-2 · level ${level.toStringAsFixed(2)} · seq $seq'),
        findsOneWidget,
      );
    }
  });

  testWidgets('frame in flight at dispose hits !mounted guard, no setState error',
      (tester) async {
    final stream = _ManualStream();

    await tester.pumpWidget(_app(LipSyncRenderer(frames: stream)));
    await tester.pump();
    stream.emit(_frame(0.4, 0));
    await tester.pumpAndSettle();
    expect(_scale(tester), closeTo(1.28, 1e-9));

    // Dispose the renderer while its (misbehaving) stream can still deliver.
    const replacement = Text('gone', key: Key('replacement'));
    await tester.pumpWidget(_app(replacement));
    await tester.pump();
    expect(find.byKey(const Key('lip-sync-pet')), findsNothing);

    // Late frame: _onFrame runs with mounted == false and must return
    // silently instead of throwing setState-after-dispose.
    stream.emit(_frame(1.0, 1));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(find.byKey(const Key('replacement')), findsOneWidget);
  });

  testWidgets('dispose while scale animation pending stays clean; remount works',
      (tester) async {
    final controller = StreamController<LipSyncRmsData>();
    addTearDown(controller.close);

    await tester.pumpWidget(
        _app(LipSyncRenderer(frames: controller.stream)));
    controller.add(_frame(1.0, 0));
    await tester.pump(); // frame applied, 80ms animation just started
    expect(tester.takeException(), isNull);

    // Tear down mid-animation, then pump past the animation duration.
    await tester.pumpWidget(_app(const Text('empty')));
    await tester.pump(const Duration(milliseconds: 200));
    expect(tester.takeException(), isNull);
    expect(find.text('empty'), findsOneWidget);

    // Remaining behaviour intact: a fresh renderer on a fresh stream renders.
    final second = StreamController<LipSyncRmsData>();
    addTearDown(second.close);
    await tester.pumpWidget(_app(LipSyncRenderer(frames: second.stream)));
    second.add(_frame(0.5, 0));
    await tester.pumpAndSettle();
    expect(_scale(tester), closeTo(1.35, 1e-9));
    expect(find.textContaining('pet-2 · level 0.50 · seq 0'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });
}
