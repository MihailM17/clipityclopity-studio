/* Clipmint BG Studio — Bulgarian NLP, filler detection, Cyrillic hook words, emoji stems & casing */
(function (root) {
  const BG_FILLER_RE = /^(ъ+|а+|е+|м+|хм+|ъъ+|аа+|мм+|ем+|еми|ами|значи|нали|така|ъхъ)[.,!?…]*$/iu;
  const EN_FILLER_RE = /^(um+|uh+|uhm+|erm+|ah+|hmm+|mm+)[.,!?…]*$/i;

  const BG_HOOK_WORDS = [
    'тайна', 'тайната', 'тайни', 'грешка', 'грешката', 'грешки', 'никога', 'винаги',
    'истина', 'истината', 'защо', 'как', 'спри', 'спрете', 'най-голямата', 'най-големият',
    'най-важното', 'най-важният', 'милион', 'милиона', 'милиони', 'хиляди', 'пари', 'парите',
    'никой', 'всички', 'всъщност', 'реално', 'буквално', 'представи', 'история', 'историята',
    'проблем', 'проблемът', 'урок', 'урокът', 'научих', 'осъзнах', 'разбрах', 'важно',
    'лудо', 'лудост', 'шокиращо', 'внимание', 'съвет', 'трик', 'бизнес', 'успех', 'провал',
    'лъжа', 'мит', 'измама', 'опасно', 'невъзможно', 'причина', 'причината', 'резултат',
    'българия', 'софия', 'българите', 'държавата', 'бъдещето', 'живота', 'животът',
  ];

  const BG_HOOK_SET = new Set(BG_HOOK_WORDS);

  // Prefix/stem matching handles Bulgarian noun/verb inflections (e.g. пари/парите/паричен -> 💰)
  const BG_EMOJI_STEMS = [
    ['пар', '💰'], ['лева', '💵'], ['евро', '💶'], ['долар', '💵'], ['приход', '💰'],
    ['богат', '🤑'], ['цен', '🏷️'], ['плащ', '💳'], ['инвест', '📈'], ['печалб', '💰'],
    ['огън', '🔥'], ['горящ', '🔥'], ['топ', '🔥'], ['брутал', '🔥'],
    ['тайн', '🤫'], ['скри', '🤫'], ['греш', '❌'], ['провал', '❌'], ['лъж', '❌'],
    ['никога', '🚫'], ['спри', '🛑'], ['спрет', '🛑'], ['стоп', '🛑'], ['забран', '🚫'],
    ['истин', '💯'], ['факт', '💯'], ['точно', '💯'], ['врем', '⏰'], ['часов', '⏰'],
    ['годин', '📅'], ['месец', '📅'], ['растеж', '📈'], ['удво', '📈'], ['резултат', '📈'],
    ['успех', '🏆'], ['побед', '🏆'], ['шампион', '🏆'], ['най-добр', '🏆'],
    ['любов', '❤️'], ['обич', '❤️'], ['сърц', '❤️'],
    ['мозък', '🧠'], ['мисл', '🤔'], ['иде', '💡'], ['защо', '🤔'], ['въпрос', '❓'],
    ['луд', '🤯'], ['шок', '🤯'], ['невероят', '🤯'], ['уау', '🤯'],
    ['живот', '✨'], ['промян', '🔄'], ['работ', '💼'], ['бизнес', '💼'], ['фирм', '🏢'],
    ['компан', '🏢'], ['екип', '👥'], ['хора', '👥'], ['клиент', '🤝'], ['партньор', '🤝'],
    ['старт', '🚀'], ['стартъп', '🚀'], ['изстрел', '🚀'], ['бърз', '⚡'], ['енерг', '⚡'],
    ['урок', '📚'], ['уч', '📚'], ['книг', '📚'], ['знан', '📚'],
    ['телефон', '📱'], ['видео', '🎬'], ['камер', '🎥'], ['подкаст', '🎙️'], ['микрофон', '🎙️'],
    ['цел', '🎯'], ['фокус', '🎯'], ['план', '📋'], ['стратег', '♟️'],
    ['смях', '😂'], ['смеш', '😂'], ['шег', '😂'], ['щаст', '😄'], ['тъж', '😢'],
    ['страх', '😱'], ['опасн', '⚠️'], ['вниман', '⚠️'], ['здрав', '💪'], ['сил', '💪'],
    ['спорт', '🏋️'], ['тренир', '💪'], ['българ', '🇧🇬'], ['софи', '🏙️'], ['пловдив', '🏙️'],
    ['варн', '🌊'], ['мор', '🌊'], ['планин', '🏔️'], ['коде', '💻'], ['програм', '💻'],
    ['изкуствен', '🤖'], ['софтуер', '💻'], ['кола', '🚗'], ['път', '🛣️'], ['дом', '🏠'],
  ];

  const BG_JUNK_RE = /^(благодаря( ви)? за гледането[.!?]*|абонирайте се( за канала)?[.!?]*|субтитри.*|превод и субтитри.*|редактор на субтитри.*|продължението следва\.+|продолжение следует\.+|субтитры.*|thank you\.?|thanks for watching!?|thank you for watching!?|subtitles by.*|please subscribe.*|you|bye\.?|\.+|♪+|\[.*\]|\(.*\))$/iu;

  function normalizeWord(s) {
    return String(s || '')
      .toLowerCase()
      .replace(/[^\p{L}\p{N}'’-]/gu, '')
      .replace(/^[-'’]+|[-'’]+$/g, '');
  }

  function isCyrillicText(s) {
    return /[\u0400-\u04FF]/.test(String(s || ''));
  }

  function isFillerWord(word, lang) {
    const t = String(word || '').trim();
    if (!t) return false;
    if (EN_FILLER_RE.test(t)) return true;
    if (lang === 'bulgarian' || isCyrillicText(t)) {
      return BG_FILLER_RE.test(t);
    }
    return false;
  }

  function isBgHookWord(word) {
    const n = normalizeWord(word);
    if (!n) return false;
    if (BG_HOOK_SET.has(n)) return true;
    return false;
  }

  function countBgHooks(text) {
    const toks = String(text || '').split(/\s+/);
    let hits = 0;
    for (const tk of toks) {
      if (isBgHookWord(tk)) hits++;
    }
    return hits;
  }

  function matchBgEmoji(word) {
    const n = normalizeWord(word);
    if (!n || n.length < 3) return null;
    for (const [stem, emoji] of BG_EMOJI_STEMS) {
      if (n.startsWith(stem)) return emoji;
    }
    return null;
  }

  function upperLocale(text, lang) {
    const s = String(text || '');
    if (lang === 'bulgarian' || isCyrillicText(s)) {
      return s.toLocaleUpperCase('bg-BG');
    }
    return s.toUpperCase();
  }

  function isHallucination(text) {
    return BG_JUNK_RE.test(String(text || '').trim());
  }

  const api = {
    BG_FILLER_RE,
    BG_HOOK_WORDS,
    BG_EMOJI_STEMS,
    BG_JUNK_RE,
    normalizeWord,
    isCyrillicText,
    isFillerWord,
    isBgHookWord,
    countBgHooks,
    matchBgEmoji,
    upperLocale,
    isHallucination,
  };

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.ClipmintBG = api;
  }
})(typeof globalThis !== 'undefined' ? globalThis : window);
