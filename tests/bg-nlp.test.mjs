import test from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const BG = require('../web/bg.js');

test('detects Bulgarian and English spoken fillers', () => {
  assert.equal(BG.isFillerWord('ъъъ,', 'bulgarian'), true);
  assert.equal(BG.isFillerWord('еми', 'bulgarian'), true);
  assert.equal(BG.isFillerWord('Значи...', 'bulgarian'), true);
  assert.equal(BG.isFillerWord('um,', 'english'), true);
  assert.equal(BG.isFillerWord('България', 'bulgarian'), false);
  assert.equal(BG.isFillerWord('бизнес', 'bulgarian'), false);
});

test('matches Bulgarian Cyrillic emoji stems across inflections', () => {
  assert.equal(BG.matchBgEmoji('парите'), '💰');
  assert.equal(BG.matchBgEmoji('грешката'), '❌');
  assert.equal(BG.matchBgEmoji('тайната'), '🤫');
  assert.equal(BG.matchBgEmoji('България!'), '🇧🇬');
  assert.equal(BG.matchBgEmoji('София'), '🏙️');
  assert.equal(BG.matchBgEmoji('стартъп'), '🚀');
  assert.equal(BG.matchBgEmoji('маса'), null);
});

test('counts Bulgarian viral hook words and uppercases with bg-BG locale', () => {
  assert.equal(BG.countBgHooks('Най-голямата грешка с парите в България'), 4);
  assert.equal(BG.upperLocale('българия и щука', 'bulgarian'), 'БЪЛГАРИЯ И ЩУКА');
});

test('filters Bulgarian and English Whisper hallucinations', () => {
  assert.equal(BG.isHallucination('Благодаря за гледането!'), true);
  assert.equal(BG.isHallucination('Субтитри: Иван Иванов'), true);
  assert.equal(BG.isHallucination('Абонирайте се за канала!'), true);
  assert.equal(BG.isHallucination('Това е истинско изречение.'), false);
});
