// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/modules/discord_settings_patch.dart';

void main() {
  test('drops hasToken and any token read from masked view; never emits token without typedToken', () {
    final maskedView = <String, dynamic>{
      'hasToken': true,
      'token': 'stale-masked-value',
      'executionMode': 'local',
    };
    final patch = buildDiscordPatch(maskedView);
    expect(patch.containsKey('hasToken'), isFalse);
    expect(patch.containsKey('token'), isFalse);
    expect(patch['executionMode'], 'local');
  });

  test('emits token only from a non-blank typedToken; blank/whitespace/null omit it', () {
    final maskedView = <String, dynamic>{
      'executionMode': 'remote',
    };
    expect(buildDiscordPatch(maskedView, typedToken: 'my-secret-token')['token'], 'my-secret-token');
    expect(buildDiscordPatch(maskedView, typedToken: '   ').containsKey('token'), isFalse);
    expect(buildDiscordPatch(maskedView, typedToken: '').containsKey('token'), isFalse);
    expect(buildDiscordPatch(maskedView, typedToken: null).containsKey('token'), isFalse);
    expect(buildDiscordPatch(maskedView).containsKey('token'), isFalse);
  });

  test('emits enum fields only for accepted values; unknown values drop entirely', () {
    final maskedView = <String, dynamic>{
      'executionMode': 'local',
      'chatMode': 'followup',
      'voiceMode': 'puppet',
      'voiceCall': 'classic',
    };
    final patch = buildDiscordPatch(maskedView);
    expect(patch['executionMode'], 'local');
    expect(patch['chatMode'], 'followup');
    expect(patch['voiceMode'], 'puppet');
    expect(patch['voiceCall'], 'classic');

    final unknown = buildDiscordPatch(<String, dynamic>{
      'executionMode': 'not-a-mode',
      'chatMode': 'steer',
    });
    expect(unknown.containsKey('executionMode'), isFalse);
    expect(unknown['chatMode'], 'steer');
  });

  test('every other key round-trips including sibling/future keys', () {
    final maskedView = <String, dynamic>{
      'executionMode': 'remote',
      'futureSiblingKey': <String>['a', 'b'],
      'someNumber': 42,
      'someBool': false,
    };
    final patch = buildDiscordPatch(maskedView);
    expect(patch['futureSiblingKey'], <String>['a', 'b']);
    expect(patch['someNumber'], 42);
    expect(patch['someBool'], false);
    expect(patch['executionMode'], 'remote');
  });

  test('empty string non-enum fields carry through, not dropped', () {
    final maskedView = <String, dynamic>{
      'executionMode': 'local',
      'someString': '',
    };
    final patch = buildDiscordPatch(maskedView);
    expect(patch.containsKey('someString'), isTrue);
    expect(patch['someString'], '');
  });

  test('whitespace-only non-enum fields carry through, not dropped', () {
    final maskedView = <String, dynamic>{
      'executionMode': 'local',
      'someString': '   ',
    };
    final patch = buildDiscordPatch(maskedView);
    expect(patch.containsKey('someString'), isTrue);
    expect(patch['someString'], '   ');
  });
}
