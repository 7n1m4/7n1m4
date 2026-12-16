// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/speech/tts_chunker.dart';

void main() {
  group('TtsChunker', () {
    test('splits on terminal punctuation when fed character by character', () {
      final chunker = TtsChunker();
      final chunks = <String>[];
      for (final c in 'Hello world. How are you? I am doing fine!'.split('')) {
        chunks.addAll(chunker.push(c));
      }
      expect(chunks, ['Hello world.', 'How are you?', 'I am doing fine!']);
    });

    test('strips ACT markers split across chunks without leaking fragments', () {
      final chunker = TtsChunker();
      final chunks = <String>[];
      chunks.addAll(chunker.push('<|ACT:emo'));
      chunks.addAll(chunker.push('tion="happy"|>'));
      chunks.addAll(chunker.push('Hello.'));
      expect(chunks, isEmpty);
      expect(chunker.flush(), ['Hello.']);
    });

    test('strips markdown fenced code blocks from spoken output', () {
      final chunker = TtsChunker();
      final chunks = <String>[];
      chunks.addAll(chunker.push(
        'Here is code:\n```dart\nprint(\'hi\');\n```\nDone.',
      ));
      expect(chunks, ['Here is code: Done.']);
    });

    test('decimals and abbreviations do not prematurely split a sentence', () {
      final chunker = TtsChunker();
      final chunks = <String>[];
      chunks.addAll(chunker.push(
        'The value is 3.14. Dr. Smith said hello. Goodbye everyone.',
      ));
      expect(chunks, [
        'The value is 3.14.',
        'Dr. Smith said hello.',
        'Goodbye everyone.',
      ]);
    });

    test('CJK sentence punctuation emits chunks cleanly', () {
      final chunker = TtsChunker();
      // First boundary reaches minChunkChars; remainder drains on flush.
      expect(
        chunker.push('こんにちはこんにちはこんにちは。今日は！'),
        ['こんにちはこんにちはこんにちは。'],
      );
      expect(chunker.flush(), ['今日は！']);
    });

    test('flush emits remaining buffered text', () {
      final chunker = TtsChunker();
      expect(chunker.push('Hello'), isEmpty);
      expect(chunker.flush(), ['Hello']);
    });

    test('reset clears pending buffer so the next turn starts clean', () {
      final chunker = TtsChunker();
      expect(chunker.push('Hello'), isEmpty);
      expect(chunker.flush(), ['Hello']);
      chunker.reset();
      expect(chunker.push('World'), isEmpty);
      expect(chunker.flush(), ['World']);
    });
  });
}
