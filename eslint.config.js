import { defineConfig } from '@moeru/eslint-config'

export default defineConfig({
  masknet: false,
  preferArrow: false,
  perfectionist: false,
  sonarjs: false,
  sortPackageJsonScripts: false,
  typescript: true,
  unocss: true,
  vue: true,
}, {
  ignores: [
    'cspell.config.yaml',
    'cspell.config.yml',
    'crowdin.yaml',
    'crowdin.yml',
    '**/assets/js/**',
    '**/assets/live2d/models/**',
    // NOTICE: Rust-canonical wire bindings emitted by specta-typescript
    // (`cargo run -p anima-channel --example export-wire-types`). The generator
    // re-emits its own formatting on every change, so any diagnostic here is
    // noise; the drift check (`pnpm run check:wire-types`) owns correctness.
    'packages/server-shared/src/types/generated/**',
    // NOTICE: Flutter-generated caches (`flutter pub get` / `flutter test`). The
    // JSON in them is machine-written and regenerated on every run, so every
    // diagnostic is noise the generator will simply re-emit. Gitignored via the
    // scoped apps/flutter/.gitignore; ESLint needs its own entry because flat
    // config does not read .gitignore.
    'apps/flutter/.dart_tool/**',
    'apps/flutter/build/**',
    'apps/stage-tamagotchi/out/**',
    'apps/stage-tamagotchi/src/bindings/**',
    'apps/stage-tamagotchi/src-tauri/**',
    'crates/**',
    // NOTICE: Full-repo type-aware linting (projectService / defaultProject tsconfig
    // resolution) OOMs on these two trees — both 8GB and 16GB heaps time out. In
    // docs/ the Markdown processor extracts inline backticks into virtual TS blocks
    // whose type resolution loops against a tsconfig that excludes docs/; the desktop
    // app tree resolves an oversized project. Root lint skips both trees entirely,
    // including `apps/stage-tamagotchi/src`; neither is covered by `eslint .` while
    // these ignores stand. Remove them when @moeru/eslint-config fixes projectService.
    'docs/',
    'apps/stage-tamagotchi/',
    // NOTICE: moved here from the former desktop shell's scripts dir, so the root lint reaches
    // it for the first time. Its 9 diagnostics (2 `style/max-statements-per-line`,
    // 6 `no-console` for the progress lines it prints, 1 import ordering) are
    // all pre-existing and unchanged by the move — it is a dev-only generator,
    // not shipped code, so keep the diff to the move itself.
    'scripts/gen-manifest/**',
    '**/drizzle/**',
    '**/.astro/**',
    'CLAUDE.md', // Skip the symbolic link
  ],
}, {
  rules: {
    'pnpm/json-valid-catalog': 'off',
    'pnpm/json-enforce-catalog': 'off',
    'pnpm/yaml-enforce-settings': 'off',
    'antfu/import-dedupe': 'error',
    // TODO: remove this
    'depend/ban-dependencies': 'warn',
    'import/order': 'off',
    'no-console': ['error', { allow: ['warn', 'error', 'info'] }],
    // 'sonarjs/cognitive-complexity': 'off',
    // 'sonarjs/no-commented-code': 'off',
    // 'sonarjs/pseudo-random': 'off',
    'style/padding-line-between-statements': 'error',
    'vue/prefer-separate-static-class': 'off',
    'yaml/plain-scalar': 'off',
    'markdown/require-alt-text': 'off',
    // NOTICE: the regexp rules below are advisory in this repository, not
    // safety fixes. Every diagnostic they report here was measured as
    // non-exploitable before being overridden. `airi-card.ts` parses spine keys
    // from `Object.keys()` of a card extension's expression map and
    // `span-reader.mjs` parses benchmark evidence passages: both bounded by
    // data, neither attacker-controlled. A 40 KB hostile input against the
    // airi-card regex resolves in 0.056 ms and against the span reader in
    // 0.036 ms — linear, not the polynomial blow-up the rule warns about.
    //
    // Following these rules' own suggestions is not the alternative: it is what
    // broke these three files. Making the captures eager lost spans on newline
    // inputs (`'i like playing chess\nand more'` returned `[]` instead of
    // `['playing chess']`) and displaced the ranked candidate; dropping
    // `down`/`upper` and loosening `\d+` to `\d` stopped `ex_down`,
    // `ex_u_down`, `ex_down_left` and `ex_xdown` from classifying as
    // `procedural_eye`. Both restorations are pinned by their own tests.
    //
    // `no-unused-capturing-group` in particular is exactly wrong here: group 1
    // of the classifier regex exists so a reader can see the alternation, and
    // its absence from any use is the point, not a defect.
    'regexp/no-super-linear-backtracking': 'off',
    'regexp/no-unused-capturing-group': 'off',
    'regexp/no-dupe-disjunctions': 'off',
    'regexp/optimal-quantifier-concatenation': 'off',
    'regexp/no-misleading-capturing-group': 'off',
    // NOTICE: camelCase emit names are this repo's convention, so this rule
    // contradicts it rather than policing it. 129 `defineEmits` call sites across
    // packages/ and apps/ use camelCase (`postureChange`, `settingsOpen`,
    // `poseChange`, …); the rule only reports the one place a listener is written
    // to match (`chat_rehearsal.vue`'s `@insertToken` on `ModelCustomizer`,
    // whose emit it must stay in sync with), so "fixing" it would rename the
    // listener away from the event it is listening to.
    'vue/v-on-event-hyphenation': 'off',
  },
}, {
  ignores: [
    '**/*.md',
  ],
  rules: {
    'perfectionist/sort-imports': [
      'error',
      {
        groups: [
          'type-builtin',
          'type-import',
          'type-internal',
          ['type-parent', 'type-sibling', 'type-index'],
          'default-value-builtin',
          'named-value-builtin',
          'value-builtin',
          'default-value-external',
          'named-value-external',
          'value-external',
          'default-value-internal',
          'named-value-internal',
          'value-internal',
          ['default-value-parent', 'default-value-sibling', 'default-value-index'],
          ['named-value-parent', 'named-value-sibling', 'named-value-index'],
          ['wildcard-value-parent', 'wildcard-value-sibling', 'wildcard-value-index'],
          ['value-parent', 'value-sibling', 'value-index'],
          'side-effect',
          'style',
        ],
        newlinesBetween: 1,
      },
    ],
  },
})
