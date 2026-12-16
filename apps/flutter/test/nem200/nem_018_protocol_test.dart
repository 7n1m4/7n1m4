// SPDX-License-Identifier: MIT
//
// nem_018 protocol.dart edge cases: encode/auth frames, EventTopic wire decoding,
// GatewayEventFrame.fromJson tolerances, unknown event topics, malformed JSON/type
// errors, and parseEventPayload unknown-topic dispatch.

import 'dart:convert';

import 'package:anima_control/daemon_client/protocol.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('constants and encode frames produce exact wire shapes', () {
    expect(kProtocolId, 'airi-channel/1');
    expect(kDefaultWsPath, '/ws');

    expect(jsonDecode(encodeAuthFrame('tok-1')), <String, dynamic>{
      'type': 'auth',
      'authToken': 'tok-1',
    });
    expect(jsonDecode(encodeModuleAuthFrame('tok-2')), <String, dynamic>{
      'type': 'module:authenticate',
      'data': <String, dynamic>{'token': 'tok-2'},
    });
    expect(jsonDecode(encodePingFrame()), <String, dynamic>{'type': 'ping'});
  });

  test('EventTopic.fromWire decodes all known topics and absorbs unknown', () {
    expect(EventTopic.fromWire('lip_sync.rms'), EventTopic.lipSyncRms);
    expect(EventTopic.fromWire('emotion.tag'), EventTopic.emotionTag);
    expect(EventTopic.fromWire('token.delta'), EventTopic.tokenDelta);
    expect(EventTopic.fromWire('presence.changed'), EventTopic.presenceChanged);
    expect(EventTopic.fromWire('status.changed'), EventTopic.statusChanged);
    expect(EventTopic.fromWire('settings.changed'), EventTopic.settingsChanged);
    expect(EventTopic.fromWire('live_session.frame'), EventTopic.liveSessionFrame);
    expect(EventTopic.fromWire('stt_session.frame'), EventTopic.sttSessionFrame);
    expect(EventTopic.fromWire('acp.event'), EventTopic.acpEvent);

    final unknown = EventTopic.fromWire('newer.topic.v9');
    expect(unknown, EventTopic.unknown);
    expect(unknown.wireName, '');
    expect(EventTopic.unknown.wireName, '');
  });

  test('GatewayEventFrame.fromJson tolerances and unknown topic preservation', () {
    // unknown topic: rawTopic preserved verbatim, topic typed as unknown.
    final unknownFrame = GatewayEventFrame.fromJson(<String, dynamic>{
      'topic': 'brand.new.topic',
      'data': <String, dynamic>{'k': 'v'},
      'id': 9,
    });
    expect(unknownFrame.topic, EventTopic.unknown);
    expect(unknownFrame.rawTopic, 'brand.new.topic');
    expect(unknownFrame.data, <String, dynamic>{'k': 'v'});
    expect(unknownFrame.id, 9);

    // non-string topic collapses to empty rawTopic and unknown topic.
    final badTopicFrame = GatewayEventFrame.fromJson(<String, dynamic>{
      'topic': 42,
      'data': <String, dynamic>{'a': 1},
    });
    expect(badTopicFrame.topic, EventTopic.unknown);
    expect(badTopicFrame.rawTopic, '');
    expect(badTopicFrame.id, isNull);

    // non-map data collapses to an empty map; known topic still decoded.
    final badDataFrame = GatewayEventFrame.fromJson(<String, dynamic>{
      'topic': 'token.delta',
      'data': 'not a map',
    });
    expect(badDataFrame.topic, EventTopic.tokenDelta);
    expect(badDataFrame.rawTopic, 'token.delta');
    expect(badDataFrame.data, isEmpty);

    // known topic round-trip: rawTopic equals wireName.
    final delta = GatewayEventFrame.fromJson(<String, dynamic>{
      'topic': 'token.delta',
      'data': <String, dynamic>{'text': 'hi'},
    });
    expect(delta.topic, EventTopic.tokenDelta);
    expect(delta.rawTopic, EventTopic.tokenDelta.wireName);
  });

  test('parseEventPayload unknown topics and malformed payloads yield null', () {
    // unknown topic -> null regardless of payload shape.
    final unknownFrame = GatewayEventFrame.fromJson(<String, dynamic>{
      'topic': 'future.topic',
      'data': <String, dynamic>{'subject': 'x', 'state': 'y', 'seq': 1, 'ts_ms': 2},
    });
    expect(parseEventPayload(unknownFrame), isNull);

    // token.delta is not handled by parseEventPayload -> null.
    final deltaFrame = GatewayEventFrame.fromJson(<String, dynamic>{
      'topic': 'token.delta',
      'data': <String, dynamic>{'text': 'hi'},
    });
    expect(parseEventPayload(deltaFrame), isNull);

    // known topic with malformed payload -> null.
    final badPresence = GatewayEventFrame.fromJson(<String, dynamic>{
      'topic': 'presence.changed',
      'data': <String, dynamic>{
        'subject': 'daemon',
        'state': 'awake',
        'seq': '7',
        'ts_ms': 999,
      },
    });
    expect(parseEventPayload(badPresence), isNull);

    final badStatus = GatewayEventFrame.fromJson(<String, dynamic>{
      'topic': 'status.changed',
      'data': <String, dynamic>{
        'core_available': true,
        'store_available': true,
        'store_health': 42,
        'seq': 5,
        'ts_ms': 777,
      },
    });
    expect(parseEventPayload(badStatus), isNull);

    final badAcp = GatewayEventFrame.fromJson(<String, dynamic>{
      'topic': 'acp.event',
      'data': <String, dynamic>{
        'kind': 'permission',
        'sessionId': 99,
        'seq': 1,
        'ts_ms': 2,
      },
    });
    expect(parseEventPayload(badAcp), isNull);

    // valid presence payload parses through.
    final goodPresence = GatewayEventFrame.fromJson(<String, dynamic>{
      'topic': 'presence.changed',
      'data': <String, dynamic>{
        'subject': 'daemon',
        'state': 'sleeping',
        'seq': 8,
        'ts_ms': 1000,
      },
    });
    final parsed = parseEventPayload(goodPresence);
    expect(parsed, isA<PresenceChangedData>());
    expect((parsed! as PresenceChangedData).tsMs, 1000);
  });

  test('ServerFrame.parse event frames keep known and unknown topics typed', () {
    // known event topic decoded into typed envelope.
    final delta = ServerFrame.parse(jsonEncode(<String, dynamic>{
      'type': 'event',
      'topic': 'token.delta',
      'data': <String, dynamic>{'text': 'hello'},
    }));
    expect(delta.kind, ServerFrameKind.event);
    expect(delta.event, isNotNull);
    expect(delta.event!.topic, EventTopic.tokenDelta);
    expect(delta.event!.rawTopic, 'token.delta');
    expect(delta.parseError, isNull);

    // unknown event topic stays event kind with topic unknown and rawTopic kept.
    final future = ServerFrame.parse(jsonEncode(<String, dynamic>{
      'type': 'event',
      'topic': 'newer.topic.v9',
      'data': <String, dynamic>{},
    }));
    expect(future.kind, ServerFrameKind.event);
    expect(future.event!.topic, EventTopic.unknown);
    expect(future.event!.rawTopic, 'newer.topic.v9');
    expect(future.parseError, isNull);

    // event frame missing topic -> topic unknown, rawTopic ''.
    final noTopic = ServerFrame.parse(jsonEncode(<String, dynamic>{
      'type': 'event',
      'data': <String, dynamic>{},
    }));
    expect(noTopic.kind, ServerFrameKind.event);
    expect(noTopic.event!.topic, EventTopic.unknown);
    expect(noTopic.event!.rawTopic, '');
  });

  test('ServerFrame.parse malformed JSON and type errors stay total', () {
    // invalid JSON.
    final badJson = ServerFrame.parse('not json at all {{{');
    expect(badJson.kind, ServerFrameKind.unknown);
    expect(badJson.raw, isEmpty);
    expect(badJson.parseError, startsWith('invalid JSON:'));

    // non-object JSON.
    final nonObject = ServerFrame.parse(jsonEncode(<int>[1, 2, 3]));
    expect(nonObject.kind, ServerFrameKind.unknown);
    expect(nonObject.raw, isEmpty);
    expect(nonObject.parseError, 'frame is not a JSON object');

    // missing type.
    final missingType = ServerFrame.parse(jsonEncode(<String, dynamic>{
      'data': 'no type here',
    }));
    expect(missingType.kind, ServerFrameKind.unknown);
    expect(missingType.parseError, 'unknown frame type: null');

    // unknown type.
    final unknownType = ServerFrame.parse(jsonEncode(<String, dynamic>{
      'type': 'something:newer',
      'payload': 7,
    }));
    expect(unknownType.kind, ServerFrameKind.unknown);
    expect(unknownType.parseError, 'unknown frame type: something:newer');

    // error frame with non-map error -> error null.
    final badError = ServerFrame.parse(jsonEncode(<String, dynamic>{
      'type': 'error',
      'error': 'not a map',
    }));
    expect(badError.kind, ServerFrameKind.error);
    expect(badError.error, isNull);
  });
}
