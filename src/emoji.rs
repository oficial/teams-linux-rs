//! Bounded local Unicode palette. GIFs/stickers require their own service flow.
use crate::i18n::tr;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Category {
    #[default]
    Recent,
    Faces,
    Hands,
    People,
    Animals,
    Food,
    Places,
    Objects,
    Sports,
    Symbols,
}

impl Category {
    pub const ALL: [Self; 10] = [Self::Recent, Self::Faces, Self::Hands, Self::People,
        Self::Animals, Self::Food, Self::Places, Self::Objects, Self::Sports, Self::Symbols];
    pub fn label(self) -> &'static str {
        match self {
            Self::Recent => tr("Recent"), Self::Faces => tr("Smileys and emotion"), Self::Hands => tr("Gestures"),
            Self::People => tr("People"), Self::Animals => tr("Animals and nature"), Self::Food => tr("Food and drink"),
            Self::Places => tr("Travel and places"), Self::Objects => tr("Objects"), Self::Sports => tr("Activities"), Self::Symbols => tr("Symbols"),
        }
    }
}

pub struct Entry { pub value: &'static str, pub name: &'static str, pub category: Category }
impl Entry {
    pub fn label(&self) -> &str {
        crate::reaction_catalog::for_unicode(self.value).map_or(self.value, |entry| entry.label())
    }
}

macro_rules! entries {
    ($($category:ident => [$(($value:literal, $name:literal)),* $(,)?]),* $(,)?) => {
        pub const ENTRIES: &[Entry] = &[$($(Entry { value: $value, name: $name, category: Category::$category },)*)*];
    };
}

entries! {
    Hands => [("👊", "soco cumprimento"), ("🙏", "obrigado oração por favor"), ("🙌", "mãos celebração"),
        ("👏", "palmas parabéns"), ("🫶", "mãos coração amor"), ("👎", "não desaprovar"), ("☝️", "apontar acima"),
        ("🤞", "dedos cruzados sorte"), ("👍", "sim gostei positivo"), ("👋", "olá tchau acenar"), ("👌", "ok perfeito"), ("💪", "força")],
    Faces => [("😆", "rindo sorriso"), ("👀", "olhos olhando"), ("🤯", "cabeça explodindo surpresa"),
        ("🤭", "risada mão boca"), ("😡", "bravo raiva"), ("😀", "feliz sorriso"), ("🤔", "pensando dúvida"),
        ("🥹", "emocionado gratidão"), ("😊", "contente tímido"), ("🤣", "gargalhada rindo"),
        ("😬", "careta nervoso"), ("😰", "preocupado ansiedade"), ("😕", "confuso"), ("💩", "cocô"),
        ("🤩", "estrelas incrível"), ("😸", "gato sorriso"), ("🤐", "boca fechada silêncio"), ("😳", "envergonhado"),
        ("😂", "riso lágrimas"), ("🙃", "cabeça baixo"), ("😎", "óculos sol legal"), ("😍", "apaixonado amor"),
        ("🥳", "festa comemorar"), ("😴", "dormindo sono"), ("😢", "triste lágrima"), ("😭", "chorando"), ("😮", "surpreso")],
    People => [("👩‍💻", "desenvolvedora programadora"), ("👨‍💻", "desenvolvedor programador"),
        ("🧑‍💻", "pessoa computador"), ("👷", "trabalho construção"), ("🧑‍🚀", "astronauta"), ("🧑‍🎓", "estudante formatura")],
    Animals => [("🐶", "cachorro cão"), ("🐱", "gato"), ("🐻", "urso"), ("🐼", "panda"),
        ("🙈", "macaco não vi"), ("🦀", "caranguejo rust"), ("🦋", "borboleta"), ("🌻", "girassol flor"), ("🌱", "planta broto")],
    Food => [("🍕", "pizza"), ("🍔", "hambúrguer"), ("🍎", "maçã"), ("🍌", "banana"),
        ("🍰", "bolo aniversário"), ("☕", "café"), ("🍵", "chá"), ("🍿", "pipoca")],
    Places => [("🚀", "foguete lançamento"), ("✈️", "avião viagem"), ("🚗", "carro"), ("🚲", "bicicleta"),
        ("🏠", "casa"), ("🏢", "escritório prédio"), ("🏖️", "praia férias"), ("🌍", "mundo terra")],
    Objects => [("🎉", "festa celebração"), ("💡", "ideia lâmpada"), ("💻", "computador notebook"),
        ("📱", "celular telefone"), ("📚", "livros estudo"), ("📎", "anexo clipe"), ("🔧", "ferramenta conserto"), ("🕒", "relógio hora")],
    Sports => [("⚽", "futebol bola"), ("🏀", "basquete"), ("🏆", "troféu vitória"), ("🥇", "medalha ouro"), ("🎯", "alvo meta"), ("🎮", "videogame jogo")],
    Symbols => [("❤️", "coração amor"), ("✅", "concluído certo sim"), ("❌", "cancelar não erro"),
        ("⚠️", "atenção aviso"), ("⭐", "estrela favorito"), ("🔥", "fogo"), ("💯", "cem perfeito"), ("🇧🇷", "brasil bandeira"), ("🇺🇸", "estados unidos bandeira")],
}

pub fn supported(value: &str) -> bool { ENTRIES.iter().any(|entry| entry.value == value) }

fn normalize(value: &str) -> String {
    value.to_lowercase().chars().map(|c| match c {
        'á' | 'à' | 'ã' | 'â' => 'a', 'é' | 'ê' => 'e', 'í' => 'i',
        'ó' | 'ô' | 'õ' => 'o', 'ú' => 'u', 'ç' => 'c', _ => c,
    }).collect()
}

pub fn visible(category: Category, query: &str, recent: &[String]) -> Vec<&'static Entry> {
    let query = normalize(query);
    if !query.trim().is_empty() {
        return ENTRIES.iter().filter(|entry| {
            let name = normalize(entry.name);
            query.split_whitespace().all(|word| name.contains(word)) || entry.value == query
                || crate::reaction_catalog::for_unicode(entry.value)
                    .is_some_and(|entry| crate::reaction_catalog::matches_query(entry, &query))
        }).collect();
    }
    if category == Category::Recent && !recent.is_empty() {
        return recent.iter().filter_map(|value| ENTRIES.iter().find(|entry| entry.value == value)).collect();
    }
    ENTRIES.iter().filter(|entry| category == Category::Recent || entry.category == category).collect()
}

pub fn remember(recent: &mut Vec<String>, value: &str) {
    if !supported(value) { return; }
    recent.retain(|old| old != value && supported(old));
    recent.insert(0, value.into());
    recent.truncate(36);
}

/// Text emoticons and `:shortcode:` forms Teams expands while composing.
/// Ordered longest first so `:-)` wins over `:)`.
const TEXT_EMOTICONS: &[(&str, &str)] = &[
    (":'-(", "😢"), (":'(", "😢"),
    (":-)", "🙂"), (":-D", "😄"), (":-d", "😄"), (":-(", "🙁"), (":-P", "😛"),
    (":-p", "😛"), (":-O", "😮"), (":-o", "😮"), (":-|", "😐"), (":-/", "😕"),
    (":-S", "😟"), (":-s", "😟"), (":-*", "😘"), (";-)", "😉"),
    (":)", "🙂"), (":D", "😄"), (":d", "😄"), (":(", "🙁"), (":P", "😛"),
    (":p", "😛"), (":O", "😮"), (":o", "😮"), (":|", "😐"), (":/", "😕"),
    (":S", "😟"), (":s", "😟"), (":*", "😘"), (";)", "😉"), ("<3", "❤️"),
];
const SHORTCODES: &[(&str, &str)] = &[
    ("smile", "😄"), ("grin", "😁"), ("joy", "😂"), ("laughing", "😆"),
    ("wink", "😉"), ("blush", "😊"), ("heart_eyes", "😍"), ("thinking", "🤔"),
    ("cry", "😢"), ("sob", "😭"), ("angry", "😡"), ("scream", "😱"),
    ("open_mouth", "😮"), ("neutral_face", "😐"), ("confused", "😕"),
    ("sunglasses", "😎"), ("sleeping", "😴"), ("partying_face", "🥳"),
    ("heart", "❤️"), ("+1", "👍"), ("thumbsup", "👍"), ("thumbs_up", "👍"),
    ("-1", "👎"), ("thumbsdown", "👎"), ("thumbs_down", "👎"),
    ("ok_hand", "👌"), ("clap", "👏"), ("pray", "🙏"), ("wave", "👋"),
    ("muscle", "💪"), ("fire", "🔥"), ("rocket", "🚀"), ("tada", "🎉"),
    ("100", "💯"), ("eyes", "👀"), ("poop", "💩"), ("coffee", "☕"),
    ("pizza", "🍕"), ("check", "✅"), ("white_check_mark", "✅"), ("x", "❌"),
    ("warning", "⚠️"), ("star", "⭐"), ("sunny", "☀️"), ("bug", "🐛"),
    ("crab", "🦀"), ("dog", "🐶"), ("cat", "🐱"), ("rose", "🌹"),
];

fn ascii_matches(graphemes: &[&str], start: usize, pattern: &str) -> Option<usize> {
    let bytes = pattern.as_bytes();
    for (offset, &byte) in bytes.iter().enumerate() {
        if graphemes.get(start + offset)?.as_bytes() != [byte] {
            return None;
        }
    }
    Some(bytes.len())
}

fn left_boundary(graphemes: &[&str], index: usize) -> bool {
    if index == 0 {
        return true;
    }
    let previous = graphemes[index - 1].chars().last().unwrap_or(' ');
    previous.is_whitespace()
        || matches!(
            previous,
            '(' | '[' | '{' | '<' | '"' | '\'' | '“' | '‘' | '>' | ',' | '.' | ';' | '!' | '?' | '—' | '–'
        )
}

fn right_boundary(graphemes: &[&str], end: usize) -> bool {
    let Some(next) = graphemes.get(end) else {
        return true;
    };
    let first = next.chars().next().unwrap_or(' ');
    !first.is_alphanumeric() && !matches!(first, '_' | ':' | '/')
}

fn match_shortcode(graphemes: &[&str], start: usize) -> Option<(usize, &'static str)> {
    if graphemes.get(start) != Some(&":") {
        return None;
    }
    let mut end = start + 1;
    while end < graphemes.len() {
        let grapheme = graphemes[end];
        let character = grapheme.chars().next()?;
        if grapheme.len() == 1
            && (character.is_ascii_alphanumeric() || matches!(character, '_' | '+' | '-'))
        {
            end += 1;
        } else {
            break;
        }
    }
    if end - start < 3 || end - start > 26 || graphemes.get(end) != Some(&":") {
        return None;
    }
    if !right_boundary(graphemes, end + 1) {
        return None;
    }
    let name: String = graphemes[start + 1..end]
        .iter()
        .map(|grapheme| grapheme.to_ascii_lowercase())
        .collect();
    SHORTCODES
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, value)| (end + 1 - start, *value))
}

fn match_emoticon(graphemes: &[&str], start: usize) -> Option<(usize, &'static str)> {
    for (pattern, value) in TEXT_EMOTICONS {
        if let Some(length) = ascii_matches(graphemes, start, pattern) {
            if right_boundary(graphemes, start + length) {
                return Some((length, value));
            }
        }
    }
    None
}

/// Expand Teams-style text emoticons (`:D`, `:-)`, `<3`, `:smile:`, …) into
/// Unicode emoji. `caret` and the returned caret are grapheme indices.
/// Tokens inside inline/fenced code, URLs and words are left untouched.
pub fn expand_text_emoticons(input: &str, caret: usize) -> (String, usize) {
    use unicode_segmentation::UnicodeSegmentation;
    let graphemes: Vec<&str> = input.graphemes(true).collect();
    let caret = caret.min(graphemes.len());
    let mut edits: Vec<(usize, usize, &'static str)> = Vec::new();
    let mut index = 0usize;
    let mut in_fence = false;
    let mut in_inline = false;
    while index < graphemes.len() {
        if graphemes[index] == "`" {
            let mut run = 1usize;
            while index + run < graphemes.len() && graphemes[index + run] == "`" {
                run += 1;
            }
            if run >= 3 {
                in_fence = !in_fence;
            } else if !in_fence {
                in_inline = !in_inline;
            }
            index += run;
            continue;
        }
        if in_fence || in_inline || !left_boundary(&graphemes, index) {
            index += 1;
            continue;
        }
        if let Some((length, value)) = match_shortcode(&graphemes, index)
            .or_else(|| match_emoticon(&graphemes, index))
        {
            edits.push((index, index + length, value));
            index += length;
            continue;
        }
        index += 1;
    }
    if edits.is_empty() {
        return (input.to_owned(), caret);
    }
    let mut expanded = String::new();
    let mut cursor = 0usize;
    for (start, end, value) in &edits {
        for grapheme in &graphemes[cursor..*start] {
            expanded.push_str(grapheme);
        }
        expanded.push_str(value);
        cursor = *end;
    }
    for grapheme in &graphemes[cursor..] {
        expanded.push_str(grapheme);
    }
    let mut delta = 0isize;
    let mut mapped = None;
    for (start, end, value) in &edits {
        let old_length = (*end - *start) as isize;
        let new_length = value.graphemes(true).count() as isize;
        if *end <= caret {
            delta += new_length - old_length;
        } else if *start < caret {
            mapped = Some((*start as isize + delta + new_length) as usize);
            break;
        }
    }
    let new_caret = mapped.unwrap_or_else(|| (caret as isize + delta).max(0) as usize);
    (expanded, new_caret)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_emoticons_and_shortcodes_expand_at_token_boundaries() {
        assert_eq!(expand_text_emoticons(":D", 2), ("😄".into(), 1));
        assert_eq!(expand_text_emoticons("oi :D tudo bem", 13), ("oi 😄 tudo bem".into(), 12));
        for (input, expected) in [
            (":)", "🙂"), (":-)", "🙂"), (";)", "😉"), (":-(", "🙁"), (":P", "😛"),
            (":o", "😮"), (":|", "😐"), (":/", "😕"), (":*", "😘"), ("<3", "❤️"),
            (":smile:", "😄"), (":+1:", "👍"), (":ThumbsUp:", "👍"), (":rocket:", "🚀"),
        ] {
            assert_eq!(expand_text_emoticons(input, input.chars().count()).0, expected, "{input}");
        }
        for untouched in [
            "https://example.com/a", "http://x", "12:30", "ratio 1:2", "a:D", "x<3y",
            "`:D`", "```\n:D\n```", "(:D)", "objeto:De", ":Desconhecido:",
        ] {
            let expected = if untouched == "(:D)" { "(😄)" } else { untouched };
            assert_eq!(expand_text_emoticons(untouched, 0).0, expected, "{untouched}");
        }
    }
    #[test]
    fn expansion_tracks_the_caret_across_several_replacements() {
        let (text, caret) = expand_text_emoticons(":D :( fim", 3);
        assert_eq!(text, "😄 🙁 fim");
        assert_eq!(caret, 2);
        let (text, caret) = expand_text_emoticons("oi :D", 5);
        assert_eq!((text.as_str(), caret), ("oi 😄", 4));
        let (text, caret) = expand_text_emoticons("oi :-) tudo", 6);
        assert_eq!((text.as_str(), caret), ("oi 🙂 tudo", 4));
    }
    #[test]
    fn searches_cross_categories_and_respect_accents_without_accepting_arbitrary_text() {
        assert!(visible(Category::Faces, "programadora", &[]).iter().any(|entry| entry.value == "👩‍💻"));
        assert!(visible(Category::Food, "cafe", &[]).iter().any(|entry| entry.value == "☕"));
        assert!(visible(Category::Hands, "🇧🇷", &[]).iter().any(|entry| entry.value == "🇧🇷"));
        assert!(visible(Category::Faces, "nenhum resultado", &[]).is_empty());
        assert!(!supported("<script>"));
        let values: std::collections::HashSet<_> = ENTRIES.iter().map(|entry| entry.value).collect();
        assert_eq!(values.len(), ENTRIES.len());
    }
    #[test]
    fn recents_are_real_bounded_unique_and_preserve_whole_emoji_sequences() {
        let mut recent = Vec::new();
        for entry in ENTRIES { remember(&mut recent, entry.value); }
        assert_eq!(recent.len(), 36);
        remember(&mut recent, "👩‍💻");
        remember(&mut recent, "👩‍💻");
        assert_eq!(recent[0], "👩‍💻");
        assert_eq!(recent.iter().filter(|value| *value == "👩‍💻").count(), 1);
        let before = recent.clone();
        remember(&mut recent, "arbitrary text");
        assert_eq!(recent, before);
        assert_eq!(visible(Category::Recent, "", &recent)[0].value, "👩‍💻");
    }
}
