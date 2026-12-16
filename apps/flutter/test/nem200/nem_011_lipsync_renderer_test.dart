// SPDX-License-Identifier: MIT

// Deterministic widget tests for LipSyncRenderer edge cases:
// zero RMS, high RMS, viseme-carrying frames, actorId filtering,
// non-monotonic seq rejection, and dispose/rebuild without error.

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/speech/viseme_analyzer.dart';
import 'package:anima_control/ui/lipsync_renderer.dart';

/// A stream whose [emit] invokes the captured listener even after the
/// subscription was cancelled. Models a frame already in flight when the
/// widget is disposed — the race the `!mounted` guard in `_onFrame` exists for.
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
  void pause([Future<void>? resumeSignal]) {}
  @override
  void resume() {}
  @override
  bool get isPaused => false;
  @override
  Future<E> asFuture<E>([E? futureValue]) =>
      _done.future.then((_) => futureValue as E);
}

LipSyncRmsData _frame({
  required double level,
  required int seq,
  String actorId = 'pet',
  int tsMs = 1700000001000,
  VisemeWeights? visemes,
}) =>
    LipSyncRmsData(
      actorId: actorId,
      level: level,
      seq: seq,
      tsMs: tsMs,
      visemes: visemes,
    );

Widget _app(Widget child) =>
    MaterialApp(home: Scaffold(body: Center(child: child)));

double _scale(WidgetTester tester) =>
    tester.widget<AnimatedScale>(find.byKey(const Key('lip-sync-pet'))).scale;

void main() {
  group('LipSyncRenderer edge cases', () {
    testWidgets('zero RMS keeps the pet at rest scale', (tester) async {
      final controller = StreamController<LipSyncRmsData>();
      addTearDown(controller.close);

      await tester.pumpWidget(_app(LipSyncRenderer(frames: controller.stream)));
      await tester.pump();
      expect(_scale(tester), 1.0);
      expect(find.textContaining('No lip-sync frames'), findsOneWidget);

      controller.add(_frame(level: 0.0, seq: 0));
      await tester.pumpAndSettle();
      expect(_scale(tester), 1.0);
      expect(find.textContaining('level 0.00'), findsOneWidget);
      expect(tester.takeException(), isNull);
    });

    testWidgets('high RMS swells the pet toward max scale', (tester) async {
      final controller = StreamController<LipSyncRmsData>();
      addTearDown(controller.close);

      await tester.pumpWidget(_app(LipSyncRenderer(frames: controller.stream)));
      await tester.pump();
      controller.add(_frame(level: 1.0, seq: 0));
      await tester.pumpAndSettle();
      expect(_scale(tester), closeTo(1.7, 1e-9));
      expect(find.textContaining('level 1.00'), findsOneWidget);
      expect(tester.takeException(), isNull);
    });

    testWidgets('viseme-carrying frames render level without error',
        (tester) async {
      final controller = StreamController<LipSyncRmsData>();
      addTearDown(controller.close);

      await tester.pumpWidget(_app(LipSyncRenderer(frames: controller.stream)));
      await tester.pump();
      controller.add(_frame(
        level: 0.5,
        seq: 3,
        visemes: VisemeWeights(aa: 0.6, oh: 0.3),
      ));
      await tester.pumpAndSettle();
      expect(_scale(tester), closeTo(1.35, 1e-9));
      expect(find.textContaining('level 0.50 · seq 3'), findsOneWidget);
      // Visemes are carried on the frame but not rendered by this sink.
      expect(tester.takeException(), isNull);
    });

    testWidgets('actorId filter ignores frames for other actors',
        (tester) async {
      final controller = StreamController<LipSyncRmsData>();
      addTearDown(controller.close);

      await tester.pumpWidget(_app(
          LipSyncRenderer(frames: controller.stream, actorId: 'pet')));
      await tester.pump();
      controller.add(_frame(level: 0.9, seq: 0, actorId: 'other'));
      await tester.pumpAndSettle();
      expect(_scale(tester), 1.0);
      expect(find.textContaining('No lip-sync frames'), findsOneWidget);
      expect(tester.takeException(), isNull);

      // Same actor still flows through.
      controller.add(_frame(level: 0.4, seq: 1));
      await tester.pumpAndSettle();
      expect(_scale(tester), closeTo(1.28, 1e-9));
      expect(find.textContaining('pet · level 0.40'), findsOneWidget);
    });

    testWidgets('non-monotonic seq is ignored', (tester) async {
      final controller = StreamController<LipSyncRmsData>();
      addTearDown(controller.close);

      await tester.pumpWidget(_app(LipSyncRenderer(frames: controller.stream)));
      await tester.pump();
      controller.add(_frame(level: 0.8, seq: 5));
      await tester.pumpAndSettle();
      expect(_scale(tester), closeTo(1.56, 1e-9));

      // Duplicate and lower seq must not reset or redraw.
      controller.add(_frame(level: 0.1, seq: 5));
      controller.add(_frame(level: 0.1, seq: 2));
      await tester.pumpAndSettle();
      expect(_scale(tester), closeTo(1.56, 1e-9));
      expect(find.textContaining('seq 5'), findsOneWidget);
      expect(find.textContaining('level 0.10'), findsNothing);
      expect(tester.takeException(), isNull);

      // Higher seq resumes normally.
      controller.add(_frame(level: 0.3, seq: 6));
      await tester.pumpAndSettle();
      expect(_scale(tester), closeTo(1.21, 1e-9));
    });

    testWidgets('dispose then late frame produces no error; remount works',
        (tester) async {
      final stream = _ManualStream();

      await tester.pumpWidget(_app(LipSyncRenderer(frames: stream)));
      await tester.pump();
      stream.emit(_frame(level: 0.6, seq: 0));
      await tester.pumpAndSettle();
      expect(_scale(tester), closeTo(1.42, 1e-9));

      // Dispose the renderer while the misbehaving stream can still deliver.
      await tester.pumpWidget(_app(const Text('replaced', key: Key('replaced'))));
      await tester.pump();
      expect(find.byKey(const Key('lip-sync-pet')), findsNothing);
      expect(find.text('replaced'), findsOneWidget);

      // Late frame: _onFrame runs with mounted == false and returns silently.
      stream.emit(_frame(level: 1.0, seq: 1));
      await tester.pump();
      expect(tester.takeException(), isNull);
      expect(find.text('replaced'), findsOneWidget);

      // A fresh renderer on a fresh stream still renders correctly.
      final second = StreamController<LipSyncRmsData>();
      addTearDown(second.close);
      await tester.pumpWidget(_app(LipSyncRenderer(frames: second.stream)));
      second.add(_frame(level: 0.2, seq: 0));
      await tester.pumpAndSettle();
      expect(_scale(tester), closeTo(1.14, 1e-9));
      expect(find.textContaining('level 0.20 · seq 0'), findsOneWidget);
      expect(tester.takeException(), isNull);
    });
  });
}
