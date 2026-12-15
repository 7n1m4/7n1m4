// SPDX-License-Identifier: GPL-3.0-or-later

// Prepending older history grows the content above the viewport. The chat
// transcript must compensate the scroll offset by exactly that growth so the
// rows under the user's eyes do not shift (history.vue loadMore:145-177).

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_screen.dart';

import 'support/fakes.dart';

class _PagingChatClient extends FakeChatClient {
  _PagingChatClient() {
    onCall = (action, payload) {
      switch (action) {
        case 'chat.history':
          if (payload?['cursor'] == 9) {
            return RpcReply(
              action: action,
              ok: true,
              data: <String, dynamic>{
                'messages': <Map<String, dynamic>>[
                  for (var i = 0; i < 6; i++)
                    <String, dynamic>{
                      'role': 'user',
                      'content': 'older-$i',
                      'createdAt': 10 + i,
                    },
                ],
                'truncated': true,
                'cursor': 8,
              },
            );
          }
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'messages': <Map<String, dynamic>>[
                for (var i = 0; i < 12; i++)
                  <String, dynamic>{
                    'role': 'user',
                    'content': 'fresh-$i',
                    'createdAt': 100 + i,
                  },
              ],
              'truncated': true,
              'cursor': 9,
            },
          );
        case 'sessions.list':
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'sessions': <Map<String, dynamic>>[],
            },
          );
        case 'cards.list':
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'cards': <Map<String, dynamic>>[],
              'truncated': false,
            },
          );
        default:
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{},
          );
      }
    };
  }
}

/// Older page whose first (newest) row is `fresh-0`, already shown as the
/// first row of the loaded page. The response is held open so a live delta
/// can grow the tail while the prepend is in flight.
class _OverlapPagingChatClient extends FakeChatClient {
  final Completer<RpcReply> pendingOlder = Completer<RpcReply>();

  @override
  Future<RpcReply> call(String action,
      {Map<String, dynamic>? payload}) async {
    if (action == 'chat.history' && payload?['cursor'] == 9) {
      return pendingOlder.future;
    }
    return super.call(action, payload: payload);
  }

  _OverlapPagingChatClient() {
    onCall = (action, payload) {
      switch (action) {
        case 'chat.history':
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'messages': <Map<String, dynamic>>[
                for (var i = 0; i < 12; i++)
                  <String, dynamic>{
                    'role': 'user',
                    'content': 'fresh-$i',
                    'createdAt': 100 + i,
                  },
              ],
              'truncated': true,
              'cursor': 9,
            },
          );
        case 'sessions.list':
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{'sessions': <Map<String, dynamic>>[]},
          );
        case 'cards.list':
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'cards': <Map<String, dynamic>>[],
              'truncated': false,
            },
          );
        default:
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{},
          );
      }
    };
  }

  void completeOlder() {
    pendingOlder.complete(
      RpcReply(
        action: 'chat.history',
        ok: true,
        data: <String, dynamic>{
          'messages': <Map<String, dynamic>>[
            for (var i = 0; i < 6; i++)
              <String, dynamic>{
                'role': 'user',
                'content': 'older-$i',
                'createdAt': 10 + i,
              },
            <String, dynamic>{
              'role': 'user',
              'content': 'fresh-0',
              'createdAt': 100,
            },
          ],
          'truncated': true,
          'cursor': 8,
        },
      ),
    );
  }
}

void main() {
  testWidgets('prepending older history keeps the viewport pinned to the same rows',
      (tester) async {
    final client = _PagingChatClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ChatScreen(client: client, initialSessionId: 's1'),
        ),
      ),
    );
    await tester.pumpAndSettle();

    // Capture the callback while the button is still built: ListView.builder
    // recycles off-screen children once we scroll to the middle.
    final loadOlder = tester
        .widget<TextButton>(find.byKey(const Key('chat-load-older-history')))
        .onPressed;
    expect(loadOlder, isNotNull);

    final controller =
        tester.widget<ListView>(find.byType(ListView)).controller!;
    expect(controller.position.maxScrollExtent, greaterThan(0),
        reason: 'the initial page must be tall enough to scroll');

    controller.jumpTo(controller.position.maxScrollExtent / 2);
    await tester.pump();
    final oldOffset = controller.offset;
    final oldExtent = controller.position.maxScrollExtent;
    expect(oldOffset, greaterThan(0));

    loadOlder!();
    await tester.pumpAndSettle();

    final delta = controller.position.maxScrollExtent - oldExtent;
    expect(delta, greaterThan(0), reason: 'older turns were prepended');
    expect(controller.offset, closeTo(oldOffset + delta, 1.0),
        reason: 'the viewport shifts by the prepended height, not back to top');

    // ListView.builder recycles off-screen rows; visit both ends to prove the
    // prepended page and the original page are both still in the transcript.
    controller.jumpTo(0);
    await tester.pump();
    expect(find.text('older-0'), findsOneWidget);
    controller.jumpTo(controller.position.maxScrollExtent);
    await tester.pump();
    expect(find.text('fresh-11'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
      'overlapping older page keeps scroll anchor while live delta grows tail',
      (tester) async {
    final client = _OverlapPagingChatClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ChatScreen(client: client, initialSessionId: 's1'),
        ),
      ),
    );
    await tester.pumpAndSettle();

    final loadOlder = tester
        .widget<TextButton>(find.byKey(const Key('chat-load-older-history')))
        .onPressed;
    expect(loadOlder, isNotNull);
    final controller =
        tester.widget<ListView>(find.byType(ListView)).controller!;
    controller.jumpTo(controller.position.maxScrollExtent / 2);
    await tester.pump();
    final oldOffset = controller.offset;
    final oldExtent = controller.position.maxScrollExtent;
    expect(oldOffset, greaterThan(0));

    // Start the prepend, then grow the live tail before it lands.
    loadOlder!();
    await tester.pump();
    client.emitEvent(
      const GatewayEventFrame(
        topic: EventTopic.tokenDelta,
        rawTopic: 'token.delta',
        data: <String, dynamic>{
          'session_id': 's1',
          'message_id': 'overlap-live',
          'delta': 'live-tail',
          'seq': 1,
          'index': 0,
          'final': false,
        },
      ),
    );
    await tester.pumpAndSettle();
    expect(controller.offset, closeTo(oldOffset, 1.0));
    // The lazy list builds the tail only when it enters the viewport.
    controller.jumpTo(controller.position.maxScrollExtent);
    await tester.pump();
    expect(find.text('live-tail'), findsOneWidget);
    controller.jumpTo(oldOffset);
    await tester.pump();
    final liveExtent = controller.position.maxScrollExtent;
    expect(liveExtent, greaterThan(oldExtent),
        reason: 'the live delta grew the tail while the prepend was in flight');

    client.completeOlder();
    await tester.pumpAndSettle();

    // Growth measured from the extent at completion time, not the
    // pre-delta extent: the anchor shifts only by the prepended page height.
    final prependDelta =
        controller.position.maxScrollExtent - liveExtent;
    expect(prependDelta, greaterThan(0));
    expect(controller.offset, closeTo(oldOffset + prependDelta, 1.0),
        reason: 'overlap prepend must not re-anchor on the stale extent');

    // The older page repeats fresh-0, which the loaded page already had:
    // the transcript keeps both copies because prepend does no dedup.
    controller.jumpTo(0);
    await tester.pump();
    expect(find.text('older-0'), findsOneWidget);
    controller.jumpTo(prependDelta);
    await tester.pump();
    expect(find.text('fresh-0'), findsNWidgets(2),
        reason: 'the overlapping row is present from both pages');
    controller.jumpTo(controller.position.maxScrollExtent);
    await tester.pump();
    expect(find.text('live-tail'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
      'live append after older prepend while scrolled away does not follow to bottom',
      (tester) async {
    // A short viewport guarantees the 12-row page is more than twice the
    // ListView height (the ListView is only the middle band of the column:
    // context bar + composer also consume this height), so a one-third
    // offset sits a full viewport away from the bottom, far outside the
    // production 16px _bottomSlop in _onScroll.
    tester.view.physicalSize = const Size(800, 360);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final client = _PagingChatClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ChatScreen(client: client, initialSessionId: 's1'),
        ),
      ),
    );
    await tester.pumpAndSettle();

    // Capture the callback while the button is still built: ListView.builder
    // recycles off-screen children once we scroll, so build it first and
    // require it to be enabled before ever scrolling away.
    final loadOlder = tester
        .widget<TextButton>(find.byKey(const Key('chat-load-older-history')))
        .onPressed;
    expect(loadOlder, isNotNull);
    final controller =
        tester.widget<ListView>(find.byType(ListView)).controller!;
    final viewport = controller.position.viewportDimension;
    final initialExtent = controller.position.maxScrollExtent;
    expect(initialExtent, greaterThan(2 * viewport),
        reason: 'the 12-row page must exceed twice the ListView viewport');
    controller.jumpTo(initialExtent / 3);
    await tester.pump();
    final awayOffset = controller.offset;
    expect(awayOffset, greaterThan(0));
    expect(awayOffset, lessThan(initialExtent - viewport),
        reason:
            'a one-third offset leaves a full viewport below it, so '
            '_onScroll clears _isAtBottom well outside the 16px slop');

    loadOlder!();
    await tester.pumpAndSettle();
    final afterPrependOffset = controller.offset;
    final afterPrependExtent = controller.position.maxScrollExtent;
    expect(afterPrependExtent, greaterThan(initialExtent),
        reason: 'the older insert grew the transcript above the viewport');
    expect(afterPrependOffset, lessThan(afterPrependExtent - viewport),
        reason:
            'the prepend shifted offset and extent by the same delta, so '
            'a full viewport still sits below: still away from bottom');

    client.emitEvent(
      const GatewayEventFrame(
        topic: EventTopic.tokenDelta,
        rawTopic: 'token.delta',
        data: <String, dynamic>{
          'session_id': 's1',
          'message_id': 'post-prepend-live',
          'delta': 'post-prepend-tail',
          'seq': 1,
          'index': 0,
          'final': false,
        },
      ),
    );
    await tester.pumpAndSettle();

    // Check the offset before moving: the lazy ListView has not built the
    // appended tail yet, so maxScrollExtent still reports the pre-append
    // extent (2000). Jumping to the bottom builds that tail, after which
    // the real extent growth becomes observable (as in the overlap case).
    expect(controller.offset, closeTo(afterPrependOffset, 1.0),
        reason: 'a live append must not yank an away-scrolled viewport to bottom');
    controller.jumpTo(controller.position.maxScrollExtent);
    await tester.pump();
    expect(find.text('post-prepend-tail'), findsOneWidget);
    expect(controller.position.maxScrollExtent, greaterThan(afterPrependExtent),
        reason: 'the live append grew the tail below the viewport');
    expect(tester.takeException(), isNull);
  });
}
