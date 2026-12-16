// SPDX-License-Identifier: MIT
// W253: didUpdateWidget progress-stream swap (110-114) and 10s detail timer
// (144-145) + _toggleExpanded guard when !_showDetail (158).

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:anima_control/features/stage/resource_status_island.dart';

const Key _pillKey = Key('resource-status-pill');
const Key _detailKey = Key('resource-status-detail');
const Duration _five = Duration(seconds: 5);
const Duration _ten = Duration(seconds: 10);

class _RecordedTimer {
  _RecordedTimer(this.duration, this.callback);
  final Duration duration;
  final void Function() callback;
  bool fired = false;
  bool cancelled = false;
  void fire() {
    if (cancelled || fired) return;
    fired = true;
    callback();
  }
}

class _ManualClock {
  final List<_RecordedTimer> timers = <_RecordedTimer>[];
  ResourceCancel create(Duration duration, void Function() callback) {
    final timer = _RecordedTimer(duration, callback);
    timers.add(timer);
    return () => timer.cancelled = true;
  }

  void fire(Duration duration) {
    timers
        .lastWhere(
          (t) => !t.fired && !t.cancelled && t.duration == duration,
        )
        .fire();
  }
}

Widget _island(
  _ManualClock clock,
  ModelStageStatus status, {
  List<String> detail = const <String>[],
  Stream<ModelLoadProgress>? progress,
}) {
  return MaterialApp(
    home: Scaffold(
      body: Stack(
        children: <Widget>[
          ResourceStatusIsland(
            status: status,
            detail: detail,
            progress: progress,
            timerFactory: clock.create,
          ),
        ],
      ),
    ),
  );
}

void main() {
  testWidgets('progress stream swap clears old lines and listens to new stream', (
    tester,
  ) async {
    final clock = _ManualClock();
    final oldEvents = StreamController<ModelLoadProgress>.broadcast();
    final newEvents = StreamController<ModelLoadProgress>.broadcast();
    addTearDown(() async {
      await oldEvents.close();
      await newEvents.close();
    });

    // Mount loading (shown at once, detail expanded) with old stream.
    await tester.pumpWidget(
      _island(clock, ModelStageStatus.loading, progress: oldEvents.stream),
    );
    await tester.pump();
    expect(find.byKey(_detailKey), findsOneWidget);

    await tester.runAsync(() async {
      oldEvents.add(const ModelLoadProgress(path: '/old/a.vrm', stage: 'begin'));
      await Future<void>.delayed(Duration.zero);
    });
    await tester.pump();
    expect(find.text('a.vrm · begin'), findsOneWidget);

    // Swap stream while status unchanged: didUpdateWidget 109-114.
    await tester.pumpWidget(
      _island(clock, ModelStageStatus.loading, progress: newEvents.stream),
    );
    await tester.pump();
    // Old lines cleared on swap.
    expect(find.text('a.vrm · begin'), findsNothing);
    expect(find.byKey(_detailKey), findsOneWidget);

    // Old stream no longer listened to.
    await tester.runAsync(() async {
      oldEvents.add(const ModelLoadProgress(path: '/old/b.vrm', stage: 'loaded'));
      newEvents.add(const ModelLoadProgress(path: '/new/c.vrm', stage: 'begin'));
      await Future<void>.delayed(Duration.zero);
    });
    await tester.pump();
    expect(find.text('b.vrm · loaded'), findsNothing);
    expect(find.text('c.vrm · begin'), findsOneWidget);

    // Swap to null: cancels subscription and clears lines, no crash.
    await tester.pumpWidget(_island(clock, ModelStageStatus.loading));
    await tester.pump();
    expect(find.text('c.vrm · begin'), findsNothing);
    await tester.runAsync(() async {
      newEvents.add(const ModelLoadProgress(path: '/new/d.vrm', stage: 'loaded'));
      await Future<void>.delayed(Duration.zero);
    });
    await tester.pump();
    expect(find.text('d.vrm · loaded'), findsNothing);
    expect(find.byKey(_pillKey), findsOneWidget);
  });

  testWidgets('10s detail timer hides detail while 5s pill timer fires first', (
    tester,
  ) async {
    final clock = _ManualClock();
    // Mount loading => immediate show. Transition to ready is delayed.
    await tester.pumpWidget(_island(clock, ModelStageStatus.loading));
    await tester.pump();
    expect(find.byKey(_detailKey), findsOneWidget);
    expect(find.byKey(_pillKey), findsOneWidget);

    await tester.pumpWidget(_island(clock, ModelStageStatus.ready));
    await tester.pump();
    expect(find.text('Ready!'), findsOneWidget);
    expect(
      clock.timers.map((t) => t.duration),
      <Duration>[_five, _ten],
    );

    // Fire only 5s pill timer: pill hides, detail timer (144-145) pending.
    clock.fire(_five);
    await tester.pump();
    expect(find.byKey(_pillKey), findsNothing);

    // Fire 10s detail timer: _showDetail=false while _expanded already false
    // (set by didUpdateWidget). Pill remains hidden.
    clock.fire(_ten);
    await tester.pump();
    expect(find.byKey(_pillKey), findsNothing);
    expect(find.byKey(_detailKey), findsNothing);
  });

  testWidgets('_toggleExpanded is no-op when _showDetail is false (line 158)', (
    tester,
  ) async {
    final clock = _ManualClock();
    // Reach a state where pill is visible but _showDetail is false:
    // mount loading (showDetail=true), transition ready (delayed, _expanded=false),
    // fire 10s detail timer (_showDetail=false) but NOT 5s pill timer.
    await tester.pumpWidget(_island(clock, ModelStageStatus.loading));
    await tester.pump();
    await tester.pumpWidget(_island(clock, ModelStageStatus.ready));
    await tester.pump();
    expect(find.text('Ready!'), findsOneWidget);

    clock.fire(_ten);
    await tester.pump();
    // Pill still visible (5s timer not fired), detail hidden.
    expect(find.byKey(_pillKey), findsOneWidget);
    expect(find.byKey(_detailKey), findsNothing);

    // Tapping pill must hit _toggleExpanded guard and NOT expand detail.
    await tester.tap(find.byKey(_pillKey));
    await tester.pump();
    expect(find.byKey(_detailKey), findsNothing);
    expect(find.byKey(_pillKey), findsOneWidget);
    expect(find.text('Ready!'), findsOneWidget);
  });

  testWidgets('detail timer firing to loading shows detail after pill', (
    tester,
  ) async {
    final clock = _ManualClock();
    // Exhaust first immediate transition, then go ready (delayed), fire both,
    // then go loading again (delayed) and fire timers in order.
    await tester.pumpWidget(_island(clock, ModelStageStatus.none));
    await tester.pumpWidget(_island(clock, ModelStageStatus.loading));
    await tester.pump();
    await tester.pumpWidget(_island(clock, ModelStageStatus.ready));
    await tester.pump();
    clock.fire(_five);
    clock.fire(_ten);
    await tester.pump();
    expect(find.byKey(_pillKey), findsNothing);

    await tester.pumpWidget(_island(clock, ModelStageStatus.loading));
    await tester.pump();
    // _expanded=true immediately in didUpdateWidget, but _showDetail still
    // false until 10s timer fires; pill hidden until 5s timer.
    expect(find.byKey(_pillKey), findsNothing);
    expect(find.byKey(_detailKey), findsNothing);

    clock.fire(_five);
    await tester.pump();
    expect(find.byKey(_pillKey), findsOneWidget);
    expect(find.text('Resources loading...'), findsOneWidget);
    // Detail still gated by 10s timer even though expanded.
    expect(find.byKey(_detailKey), findsNothing);

    clock.fire(_ten);
    await tester.pump();
    expect(find.byKey(_detailKey), findsOneWidget);
    expect(find.text('Stage model: loading'), findsOneWidget);
  });
}
