// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';

void main() {
  test('the frozen channel prefix and no-texture sentinel match the native contract', () {
    expect(kAnimaRenderChannelPrefix, 'org.moeru.airi/anima/model/');
    expect(kAnimaRenderNoTexture, 4294967295);
    for (final kind in <String>['vrm', 'spine', 'mmd', 'live2d']) {
      expect(
        '$kAnimaRenderChannelPrefix$kind',
        startsWith('org.moeru.airi/anima/model/'),
      );
    }
  });
}
