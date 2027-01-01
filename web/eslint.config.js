import js from '@eslint/js';
import reactHooks from 'eslint-plugin-react-hooks';
import { readdirSync } from 'node:fs';
import { URL } from 'node:url';
import tseslint from 'typescript-eslint';

/**
 * What both pages share, then the pages, which never use each other. Each folder may import
 * only from the ones before it, and features never from each other.
 */
const PARTS = [
  {
    folder: 'shared',
    alias: '@shared',
    layers: ['lib', 'api', 'ui', 'page'],
    others: ['@', '@comb'],
  },
  {
    folder: 'src',
    alias: '@',
    layers: ['lib', 'api', 'live', 'ui', 'features', 'app'],
    others: ['@comb'],
  },
  {
    folder: 'comb/src',
    alias: '@comb',
    layers: ['lib', 'api', 'live', 'ui', 'features', 'app'],
    others: ['@'],
  },
];
/** These say nothing about how anything looks. */
const PLAIN = ['lib', 'api'];

/** One rule for each set of files: a later one would replace it. */
const only = (files, group, message) => ({
  files,
  ignores: ['**/*.test.{ts,tsx}', '**/testing/**'],
  rules: {
    'no-restricted-imports': [
      'error',
      {
        patterns: [
          { group: [...new Set([...group, '**/testing/*'])], message },
          { group: ['../*'], message: 'Name the layer: @/…' },
        ],
      },
    ],
  },
});

const boundaries = PARTS.flatMap(({ folder, alias, layers, others }) => {
  const names = (list) => list.map((layer) => `${alias}/${layer}/*`);
  const outside = others.map((other) => `${other}/**`);
  const later = (layer) => names(layers.slice(layers.indexOf(layer) + 1));
  const shared = (layer) => (PLAIN.includes(layer) ? ['@shared/ui/*', '@shared/page/*'] : []);
  const rules = layers
    .filter((layer) => layer !== 'features')
    .map((layer) =>
      only(
        [`${folder}/${layer}/**`],
        [...outside, ...later(layer), ...shared(layer)],
        `${layer} is a lower layer.`,
      ),
    );
  if (!layers.includes('features')) return rules;
  const features = readdirSync(new URL(`./${folder}/features`, import.meta.url));
  return [
    ...rules,
    ...features.map((feature) => {
      const siblings = features.filter((other) => other !== feature);
      const group = names([...siblings.map((other) => `features/${other}`), 'app']);
      return only(
        [`${folder}/features/${feature}/**`],
        [...outside, ...group],
        'Features stand alone; share below them.',
      );
    }),
  ];
});

export default tseslint.config(
  { ignores: ['**/bundle', 'test-results'] },
  js.configs.recommended,
  tseslint.configs.strictTypeChecked,
  tseslint.configs.stylisticTypeChecked,
  reactHooks.configs.flat.recommended,
  {
    languageOptions: {
      parserOptions: {
        projectService: { allowDefaultProject: ['eslint.config.js'] },
        tsconfigRootDir: import.meta.dirname,
      },
    },
    rules: {
      // A switch over a union counts once: it is a table, not nesting.
      complexity: ['error', { max: 12, variant: 'modified' }],
      'max-lines': ['error', { max: 260, skipBlankLines: true, skipComments: true }],
      'max-lines-per-function': ['error', { max: 90, skipBlankLines: true, skipComments: true }],
      '@typescript-eslint/restrict-template-expressions': ['error', { allowNumber: true }],
      '@typescript-eslint/no-confusing-void-expression': ['error', { ignoreArrowShorthand: true }],
      '@typescript-eslint/consistent-type-definitions': 'off',
    },
  },
  {
    files: ['**/*.test.{ts,tsx}', 'e2e/**', '**/testing/**'],
    rules: {
      'max-lines': 'off',
      'max-lines-per-function': 'off',
      '@typescript-eslint/no-non-null-assertion': 'off',
    },
  },
  // Playwright reads a fixture's needs from its first parameter, even when there are none.
  { files: ['e2e/**'], rules: { 'no-empty-pattern': 'off' } },
  { files: ['**/*.js'], extends: [tseslint.configs.disableTypeChecked] },
  only(['src/*.{ts,tsx}', 'comb/src/*.{ts,tsx}'], [], 'Only tests use these.'),
  ...boundaries,
);
