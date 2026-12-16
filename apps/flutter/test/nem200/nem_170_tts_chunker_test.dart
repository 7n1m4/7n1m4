// SPDX-License-Identifier: MIT

// Deterministic edge-case unit tests covering the exact public API of
// apps/flutter/lib/speech/tts_chunker.dart: sentence boundary splitting,
// abbreviations/decimals, unicode/CJK punctuation, long unpunctuated runs,
// empty/whitespace input, and flush. No platform channels, widget pump, or
// real speech provider involved.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/speech/tts_chunker.dart';

void main() {
  group('TtsChunker edge cases', () {
    test('splits on terminal punctuation at sentence boundaries', () {
      final chunker = TtsChunker();
      expect(
        chunker.push('Hello world. How are you? I am fine!'),
        ['Hello world.', 'How are you?'],
      );
      expect(chunker.flush(), ['I am fine!']);
    });

    test('abbreviations never trigger a premature sentence boundary', () {
      final chunker = TtsChunker();
      const text = 'Dr. Smith Jr. went to St. Louis, etc. Inc. Then left.';
      expect(chunker.push(text), <String>[text]);
      expect(chunker.flush(), isEmpty);
    });

    test('decimals do not split but a terminal period does', () {
      final chunker = TtsChunker();
      const preamble = 'The value is 3.14 and 2.71.';
      expect(chunker.push('$preamble Done.'), <String>[preamble]);
      expect(chunker.flush(), <String>['Done.']);
    });

    test('unicode and CJK full-width punctuation are sentence boundaries', () {
      final chunker = TtsChunker(minChunkChars: 4);
      expect(
        chunker.push('こんにちは。今日は！さようなら。'),
        ['こんにちは。', '今日は！', 'さようなら。'],
      );
      expect(chunker.flush(), isEmpty);
    });

    test('long unpunctuated run hard-splits at maxChunkChars', () {
      final chunker = TtsChunker();
      final long = 'a' * 300;
      expect(chunker.push(long), <String>['a' * 240]);
      expect(chunker.flush(), <String>['a' * 60]);
    });

    test('long unpunctuated run soft-splits at the nearest separator', () {
      final chunker = TtsChunker();
      final head = 'a' * 200;
      final tail = 'b' * 100;
      expect(chunker.push('$head $tail'), <String>[head]);
      expect(chunker.flush(), <String>[tail]);
    });

    test('empty and whitespace-only input emits nothing', () {
      final chunker = TtsChunker();
      expect(chunker.push(''), isEmpty);
      expect(chunker.push('   '), isEmpty);
      expect(chunker.push('\t\n  '), isEmpty);
      expect(chunker.flush(), isEmpty);
    });

    test('flush emits short remainders, resets, and drops non-speakable text', () {
      final chunker = TtsChunker();
      expect(chunker.push('Hi'), isEmpty);
      expect(chunker.flush(), ['Hi']);
      expect(chunker.push('Bye'), isEmpty);
      expect(chunker.flush(), ['Bye']);
      expect(chunker.push('!!!'), isEmpty);
      expect(chunker.flush(), isEmpty);
    });

    test('constructor clamps min and max chunk chars to a valid range', () {
      final zero = TtsChunker(minChunkChars: 0, maxChunkChars: 0);
      expect(zero.maxChunkChars, 1);
      expect(zero.minChunkChars, 1);

      final inverted = TtsChunker(minChunkChars: 100, maxChunkChars: 50);
      expect(inverted.maxChunkChars, 50);
      expect(inverted.minChunkChars, 50);
    });
  });
}
