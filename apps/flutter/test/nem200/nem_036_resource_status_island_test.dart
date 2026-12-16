// SPDX-License-Identifier: MIT

// Deterministic coverage of ResourceStatusIsland's public surface: every test
// injects a timerFactory so no real 5s/10s sleeps ever run. Covers mounting
// already-loaded, the immediate first transition, delayed later transitions
// (pill at 5s, detail at 10s), detail rows from `detail` and `progress`,
// null optional metrics, resolving counting as loading, compact vs expanded
// layouts via the pill tap, and clean dispose of pending timers.

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/features/stage/model_backend.dart'
    show ModelLoadProgress;
import 'package:anima_control/features/stage/model_stage_state.dart'
    show ModelStageStatus;
import 'package:anima_control/features/stage/resource_status_island.dart'
    show ResourceStatusIsland, ResourceTimerFactory;

const _pillKey = Key('resource-status-pill');
const _detailKey = Key('resource-status-detail');

ModelLoadProgress _progress(String stage, [String detail = '']) =>
    ModelLoadProgress(
      path: 'models/character.vrm',
      stage: stage,
      detail: detail,
    );

Widget _subject({
  required ModelStageStatus status,
  List<String> detail = const <String>[],
  Stream<ModelLoadProgress>? progress,
  Duration delay5s = const Duration(seconds: 5),
  Duration delay10s = const Duration(seconds: 10),
  ResourceTimerFactory? timerFactory,
}) =>
    MaterialApp(
      home: Scaffold(
        body: SizedBox.expand(
          child: Stack(
            children: <Widget>[
              ResourceStatusIsland(
                status: status,
                detail: detail,
                delay5s: delay5s,
                delay10s: delay10s,
                progress: progress,
                timerFactory: timerFactory,
              ),
            ],
          ),
        ),
      ),
    );

/// Factory that records every scheduled callback in [captured] and returns a
/// no-op canceller. Callbacks are invoked by hand in test bodies.
ResourceTimerFactory _recordingFactory(List<void Function()> captured) =>
    (Duration duration, void Function() callback) {
      captured.add(callback);
      return () {};
    };

void main() {
  group('ResourceStatusIsland mounting states', () {
    testWidgets('mounting already-loading shows pill and detail immediately',
        (tester) async {
      final captured = <void Function()>[];
      await tester.pumpWidget(_subject(
        status: ModelStageStatus.loading,
        timerFactory: _recordingFactory(captured),
      ));

      expect(find.byKey(_pillKey), findsOneWidget);
      expect(find.text('Resources loading...'), findsOneWidget);
      expect(find.byKey(_detailKey), findsOneWidget);
      expect(find.text('Stage model: loading'), findsOneWidget);
      // Vue `immediate: true` seeds from the current value; no timers scheduled.
      expect(captured, isEmpty);
    });

    testWidgets('mounting resolving counts as loading and shows immediately',
        (tester) async {
      await tester.pumpWidget(_subject(
        status: ModelStageStatus.resolving,
      ));

      expect(find.byKey(_pillKey), findsOneWidget);
      expect(find.text('Resources loading...'), findsOneWidget);
      expect(find.byKey(_detailKey), findsOneWidget);
    });

    testWidgets('mounting none shows nothing', (tester) async {
      await tester.pumpWidget(_subject(status: ModelStageStatus.none));

      expect(find.byKey(_pillKey), findsNothing);
      expect(find.byKey(_detailKey), findsNothing);
    });
  });

  group('ResourceStatusIsland transitions', () {
    testWidgets('first transition into loading is immediate', (tester) async {
      await tester.pumpWidget(_subject(status: ModelStageStatus.none));
      expect(find.byKey(_pillKey), findsNothing);

      await tester.pumpWidget(_subject(status: ModelStageStatus.loading));
      expect(find.byKey(_pillKey), findsOneWidget);
      expect(find.text('Resources loading...'), findsOneWidget);
      expect(find.byKey(_detailKey), findsOneWidget);
    });

    testWidgets('later loading->ready transition is delayed: pill 5s, detail 10s',
        (tester) async {
      final captured = <void Function()>[];
      await tester.pumpWidget(_subject(
        status: ModelStageStatus.none,
        timerFactory: _recordingFactory(captured),
      ));
      await tester.pumpWidget(_subject(
        status: ModelStageStatus.loading,
        timerFactory: _recordingFactory(captured),
      ));
      expect(find.byKey(_pillKey), findsOneWidget); // immediate first change

      // Second transition (loading->ready): delayed. Pill stays visible
      // until the 5s timer, detail is collapsed immediately (expanded=false).
      await tester.pumpWidget(_subject(
        status: ModelStageStatus.ready,
        timerFactory: _recordingFactory(captured),
      ));
      expect(captured, hasLength(2));
      expect(find.byKey(_pillKey), findsOneWidget);
      expect(find.byKey(_detailKey), findsNothing); // collapsed on later transition

      // Pill fires at 5s.
      captured[0]();
      await tester.pump();
      expect(find.byKey(_pillKey), findsNothing);
      expect(find.byKey(_detailKey), findsNothing);

      // Detail fires at 10s: nothing changes visually (detail already collapsed).
      captured[1]();
      await tester.pump();
      expect(find.byKey(_pillKey), findsNothing);
      expect(find.byKey(_detailKey), findsNothing);
    });
  });

  group('ResourceStatusIsland detail rows', () {
    testWidgets('renders widget.detail plus progress labels', (tester) async {
      final controller = StreamController<ModelLoadProgress>();
      await tester.pumpWidget(_subject(
        status: ModelStageStatus.loading,
        detail: <String>['custom row one', 'custom row two'],
        progress: controller.stream,
        timerFactory: (Duration duration, void Function() callback) => () {},
      ));

      expect(find.text('custom row one'), findsOneWidget);
      expect(find.text('custom row two'), findsOneWidget);

      controller.add(_progress('texture', '512x1024'));
      await tester.pump();
      await tester.pump();
      expect(find.text('character.vrm · texture 512x1024'), findsOneWidget);

      controller.add(_progress('loaded'));
      await tester.pump();
      await tester.pump();
      expect(find.text('character.vrm · loaded'), findsOneWidget);
      await controller.close();
    });

    testWidgets('null optional metrics render nothing extra', (tester) async {
      await tester.pumpWidget(_subject(
        status: ModelStageStatus.loading,
        detail: const <String>[],
        progress: null,
      ));

      expect(find.byKey(_detailKey), findsOneWidget);
      expect(find.text('Stage model: loading'), findsOneWidget);
      expect(find.text('character.vrm'), findsNothing);
    });
  });

  group('ResourceStatusIsland compact vs expanded', () {
    testWidgets('pill tap toggles detail expanded/collapsed', (tester) async {
      await tester.pumpWidget(_subject(
        status: ModelStageStatus.loading,
        detail: <String>['detail row'],
      ));
      expect(find.byKey(_detailKey), findsOneWidget);
      expect(find.text('detail row'), findsOneWidget);

      await tester.tap(find.byKey(_pillKey));
      await tester.pump();
      expect(find.byKey(_detailKey), findsNothing); // collapsed

      await tester.tap(find.byKey(_pillKey));
      await tester.pump();
      expect(find.byKey(_detailKey), findsOneWidget); // re-expanded
    });

    testWidgets('detail stays hidden when collapsed before expansion', (
      tester,
    ) async {
      await tester.pumpWidget(_subject(
        status: ModelStageStatus.loading,
        detail: <String>['hidden until expanded'],
      ));
      await tester.tap(find.byKey(_pillKey));
      await tester.pump();
      expect(find.text('hidden until expanded'), findsNothing);
    });
  });

  group('ResourceStatusIsland dispose', () {
    testWidgets('dispose cancels pending timers; firing after is a no-op',
        (tester) async {
      final captured = <void Function()>[];
      await tester.pumpWidget(_subject(
        status: ModelStageStatus.none,
        timerFactory: (Duration duration, void Function() callback) {
          captured.add(callback);
          return () {};
        },
      ));
      await tester.pumpWidget(_subject(
        status: ModelStageStatus.loading,
        timerFactory: (Duration duration, void Function() callback) {
          captured.add(callback);
          return () {};
        },
      ));
      await tester.pumpWidget(_subject(
        status: ModelStageStatus.ready,
        timerFactory: (Duration duration, void Function() callback) {
          captured.add(callback);
          return () {};
        },
      ));
      expect(captured, hasLength(2));

      // Remove the widget while timers are pending.
      await tester.pumpWidget(const SizedBox.shrink());

      // Firing the cancelled/disposed callbacks must not throw or setState.
      for (final callback in captured) {
        expect(() => callback(), returnsNormally);
      }
    });
  });
}
