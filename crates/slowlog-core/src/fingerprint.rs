//! Fingerprint de consultas: una sola pasada con un tokenizador a mano.
//!
//! Las cadenas, números y hex pasan a `?`, los comentarios se eliminan (solo fuera
//! de cadenas e identificadores) y las listas `IN (...)`, `VALUES (...)` y `LIMIT a, b`
//! se colapsan.

use md5::{Digest, Md5};

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// Longitud (en bytes) de un literal numérico en `s[i..]` con las reglas de `\b\d+(\.\d+)?([eE][-+]?\d+)?\b`.
fn number_len(s: &[u8], i: usize) -> Option<usize> {
    if i > 0 && is_word_byte(s[i - 1]) {
        return None;
    }
    let digits = |from: usize| {
        let mut j = from;
        while j < s.len() && s[j].is_ascii_digit() {
            j += 1;
        }
        j
    };
    let int_end = digits(i);
    if int_end == i {
        return None;
    }
    let frac_end = if int_end + 1 < s.len() && s[int_end] == b'.' && s[int_end + 1].is_ascii_digit()
    {
        Some(digits(int_end + 1))
    } else {
        None
    };
    let exp_end = |from: usize| {
        if from < s.len() && matches!(s[from], b'e' | b'E') {
            let mut j = from + 1;
            if j < s.len() && matches!(s[j], b'+' | b'-') {
                j += 1;
            }
            let e = digits(j);
            (e > j).then_some(e)
        } else {
            None
        }
    };
    let boundary = |end: usize| end >= s.len() || !is_word_byte(s[end]);
    // Mismo orden de retroceso que la expresión regular.
    let mut candidates = Vec::with_capacity(4);
    if let Some(f) = frac_end {
        if let Some(e) = exp_end(f) {
            candidates.push(e);
        }
        candidates.push(f);
    }
    if let Some(e) = exp_end(int_end) {
        candidates.push(e);
    }
    candidates.push(int_end);
    candidates
        .into_iter()
        .find(|&end| boundary(end))
        .map(|end| end - i)
}

fn hex_len(s: &[u8], i: usize) -> Option<usize> {
    if i > 0 && is_word_byte(s[i - 1]) {
        return None;
    }
    if s[i..].starts_with(b"0x") {
        let mut j = i + 2;
        while j < s.len() && s[j].is_ascii_hexdigit() {
            j += 1;
        }
        if j > i + 2 && (j >= s.len() || !is_word_byte(s[j])) {
            return Some(j - i);
        }
    }
    if s[i..].starts_with(b"x'") {
        let mut j = i + 2;
        while j < s.len() && s[j].is_ascii_hexdigit() {
            j += 1;
        }
        if j < s.len() && s[j] == b'\'' {
            return Some(j + 1 - i);
        }
    }
    None
}

/// Fin (exclusivo) de una cadena o identificador que abre en `s[i]` con la comilla `q`.
fn quoted_end(s: &[u8], i: usize, q: u8) -> Option<usize> {
    let mut j = i + 1;
    while j < s.len() {
        let b = s[j];
        if b == b'\\' && q != b'`' {
            j += 2;
        } else if b == q {
            if j + 1 < s.len() && s[j + 1] == q {
                j += 2;
            } else {
                return Some(j + 1);
            }
        } else {
            j += 1;
        }
    }
    None
}

/// Primera fase: literales a `?`, comentarios fuera, espacios colapsados, minúsculas.
fn normalize(sql: &str) -> String {
    let s = sql.as_bytes();
    let mut out = String::with_capacity(sql.len());
    let mut pending_space = false;
    let mut i = 0;
    // Añade texto ya normalizado cuidando los espacios.
    macro_rules! emit {
        ($text:expr) => {{
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push_str($text);
        }};
    }
    while i < s.len() {
        let b = s[i];
        match b {
            b'`' => {
                if let Some(end) = quoted_end(s, i, b'`') {
                    emit!(&sql[i..end].to_lowercase());
                    i = end;
                    continue;
                }
            }
            b'\'' | b'"' => {
                if let Some(end) = quoted_end(s, i, b) {
                    emit!("?");
                    i = end;
                    continue;
                }
            }
            b'/' if s.get(i + 1) == Some(&b'*') => {
                if let Some(rel) = sql[i + 2..].find("*/") {
                    pending_space = true;
                    i += 2 + rel + 2;
                    continue;
                }
            }
            b'-' if s.get(i + 1) == Some(&b'-') && matches!(s.get(i + 2), Some(b' ' | b'\t')) => {
                while i < s.len() && s[i] != b'\n' {
                    i += 1;
                }
                pending_space = true;
                continue;
            }
            b'#' => {
                while i < s.len() && s[i] != b'\n' {
                    i += 1;
                }
                pending_space = true;
                continue;
            }
            b'0'..=b'9' | b'x' => {
                if let Some(len) = hex_len(s, i).or_else(|| number_len(s, i)) {
                    emit!("?");
                    i += len;
                    continue;
                }
            }
            _ => {}
        }
        // Carácter normal.
        let c = sql[i..].chars().next().unwrap_or(' ');
        if c.is_whitespace() {
            pending_space = true;
        } else {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.extend(c.to_lowercase());
        }
        i += c.len_utf8();
    }
    out
}

fn skip_ws(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && s[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// `(?, ?, ?)` desde `s[i] == '('`; devuelve el final.
fn items_end(s: &[u8], i: usize) -> Option<usize> {
    if s.get(i) != Some(&b'(') {
        return None;
    }
    let mut j = skip_ws(s, i + 1);
    if s.get(j) != Some(&b'?') {
        return None;
    }
    j += 1;
    loop {
        let k = skip_ws(s, j);
        if s.get(k) == Some(&b',') {
            let m = skip_ws(s, k + 1);
            if s.get(m) == Some(&b'?') {
                j = m + 1;
                continue;
            }
            return None;
        }
        j = k;
        break;
    }
    (s.get(j) == Some(&b')')).then_some(j + 1)
}

fn at_boundary(s: &[u8], i: usize) -> bool {
    i == 0 || !is_word_byte(s[i - 1])
}

/// `values?(...)(,(...))*` -> `values(?+)`.
fn collapse_values(text: &str) -> String {
    let s = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut copied = 0;
    while i < s.len() {
        if s[i] == b'v' && at_boundary(s, i) && s[i..].starts_with(b"value") {
            let mut j = i + 5;
            if s.get(j) == Some(&b's') {
                j += 1;
            }
            let j = skip_ws(s, j);
            if let Some(mut end) = items_end(s, j) {
                loop {
                    let k = skip_ws(s, end);
                    if s.get(k) == Some(&b',') {
                        let m = skip_ws(s, k + 1);
                        if let Some(e) = items_end(s, m) {
                            end = e;
                            continue;
                        }
                    }
                    break;
                }
                out.push_str(&text[copied..i]);
                out.push_str("values(?+)");
                i = end;
                copied = end;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

/// `[not ]in (?, ?)` -> `[not ]in(?+)`.
fn collapse_in(text: &str) -> String {
    let s = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut copied = 0;
    while i < s.len() {
        if (s[i] == b'i' || s[i] == b'n') && at_boundary(s, i) {
            let mut start_in = i;
            let mut negated = false;
            if s[i..].starts_with(b"not") && s.get(i + 3).is_some_and(|b| b.is_ascii_whitespace()) {
                let k = skip_ws(s, i + 3);
                if s[k..].starts_with(b"in") {
                    start_in = k;
                    negated = true;
                }
            }
            if s[start_in..].starts_with(b"in") {
                let j = skip_ws(s, start_in + 2);
                if let Some(end) = items_end(s, j) {
                    out.push_str(&text[copied..i]);
                    out.push_str(if negated { "not in(?+)" } else { "in(?+)" });
                    i = end;
                    copied = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

/// `limit ?, ?` y `limit ? offset ?` -> `limit ?`.
fn collapse_limit(text: &str) -> String {
    let s = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut copied = 0;
    while i < s.len() {
        if s[i] == b'l' && at_boundary(s, i) && s[i..].starts_with(b"limit") {
            let j = skip_ws(s, i + 5);
            if j > i + 5 && s.get(j) == Some(&b'?') {
                let k = skip_ws(s, j + 1);
                let mut end = None;
                if s.get(k) == Some(&b',') {
                    let m = skip_ws(s, k + 1);
                    if s.get(m) == Some(&b'?') {
                        end = Some(m + 1);
                    }
                }
                if end.is_none() && k > j + 1 && s[k..].starts_with(b"offset") {
                    let m = skip_ws(s, k + 6);
                    if m > k + 6 && s.get(m) == Some(&b'?') {
                        end = Some(m + 1);
                    }
                }
                if let Some(end) = end {
                    out.push_str(&text[copied..i]);
                    out.push_str("limit ?");
                    i = end;
                    copied = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

/// Fingerprint canónico de una sentencia.
pub fn fingerprint(sql: &str) -> String {
    let mut text = normalize(sql);
    let trimmed = text.trim_end_matches(';').trim_end().len();
    text.truncate(trimmed);
    if let Some(rest) = text.strip_prefix("use ")
        && !rest.is_empty()
        && !rest.contains(char::is_whitespace)
    {
        return "use ?".to_string();
    }
    let text = collapse_values(&text);
    let text = collapse_in(&text);
    collapse_limit(&text)
}

/// `0x` más los últimos 16 hex (mayúsculas) del MD5, como `pt-query-digest`.
pub fn class_id(fp: &str) -> String {
    let digest = Md5::digest(fp.as_bytes());
    let mut id = String::with_capacity(18);
    id.push_str("0x");
    for byte in &digest[8..] {
        id.push_str(&format!("{byte:02X}"));
    }
    id
}

/// Etiqueta corta: verbo en mayúsculas y hasta 3 tablas (`SELECT users orders`).
pub fn abstract_label(fp: &str) -> String {
    let verb = fp
        .split(' ')
        .next()
        .filter(|v| !v.is_empty())
        .unwrap_or("?")
        .to_uppercase();
    let mut parts = vec![verb];
    parts.extend(tables_of(fp).into_iter().take(3));
    parts.join(" ")
}

/// Todas las tablas que menciona el fingerprint (tras `from|join|into|update|table|truncate`),
/// sin repetir y en orden de aparición; con esquema (`db.tabla`) si lo trae.
pub fn tables_of(fp: &str) -> Vec<String> {
    let mut tables: Vec<String> = Vec::new();
    let s = fp.as_bytes();
    let mut i = 0;
    while i < s.len() {
        if at_boundary(s, i)
            && let Some(klen) = keyword_len(&s[i..])
        {
            let mut j = skip_ws(s, i + klen);
            // `truncate table x`: la tabla es `x`, no la palabra `table`.
            if klen == 8
                && s[j..].starts_with(b"table")
                && s.get(j + 5).is_some_and(|b| b.is_ascii_whitespace())
            {
                j = skip_ws(s, j + 5);
            }
            if j > i + klen
                && let Some((name, end)) = table_name(fp, j)
            {
                if !tables.contains(&name) {
                    tables.push(name);
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    tables
}

fn keyword_len(s: &[u8]) -> Option<usize> {
    ["from", "join", "into", "update", "table", "truncate"]
        .iter()
        .find(|k| s.len() >= k.len() && s[..k.len()].eq_ignore_ascii_case(k.as_bytes()))
        .map(|k| k.len())
}

fn word_end(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && is_word_byte(s[i]) {
        i += 1;
    }
    i
}

/// `[`schema`.]`tabla`` desde `i`; devuelve el nombre y el final.
fn table_name(text: &str, i: usize) -> Option<(String, usize)> {
    let s = text.as_bytes();
    let part = |from: usize| -> Option<(usize, usize, usize)> {
        let start = if s.get(from) == Some(&b'`') {
            from + 1
        } else {
            from
        };
        let end = word_end(s, start);
        if end == start {
            return None;
        }
        let after = if s.get(end) == Some(&b'`') {
            end + 1
        } else {
            end
        };
        Some((start, end, after))
    };
    let (a_start, a_end, a_after) = part(i)?;
    if s.get(a_after) == Some(&b'.')
        && let Some((b_start, b_end, b_after)) = part(a_after + 1)
    {
        return Some((
            format!("{}.{}", &text[a_start..a_end], &text[b_start..b_end]),
            b_after,
        ));
    }
    Some((text[a_start..a_end].to_string(), a_after))
}

/// Primera posición de `needle` en `s` a profundidad 0 de paréntesis (fuera de backticks), desde `from`.
fn find_top(s: &str, needle: &str, from: usize) -> Option<usize> {
    let b = s.as_bytes();
    let n = needle.as_bytes();
    let (mut depth, mut in_tick) = (0i32, false);
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'`' => in_tick = !in_tick,
            b'(' if !in_tick => depth += 1,
            b')' if !in_tick => depth -= 1,
            _ => {}
        }
        if i >= from && depth == 0 && !in_tick && b[i..].starts_with(n) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Parte `s` por `sep` solo a profundidad 0.
fn split_top<'a>(s: &'a str, seps: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < s.len() {
        if let Some(sep) = seps.iter().find(|sep| find_top(&s[i..], sep, 0) == Some(0)) {
            out.push(&s[start..i]);
            i += sep.len();
            start = i;
        } else {
            i += s[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push(&s[start..]);
    out
}

/// Nombre de columna al inicio de una condición (`a.x = ?` -> `x`, `lower(x) = ?` -> `x`).
fn leading_column(cond: &str) -> Option<String> {
    leading_column_at(cond, 0)
}

fn leading_column_at(cond: &str, depth: u8) -> Option<String> {
    let mut c = cond.trim().trim_start_matches('(').trim();
    c = c.strip_prefix("not ").unwrap_or(c).trim_start_matches('(');
    let end = c
        .find([' ', '=', '<', '>', '!', '(', ')', ','])
        .unwrap_or(c.len());
    let token = &c[..end];
    if token.is_empty()
        || token.starts_with('?')
        || token.starts_with(|ch: char| ch.is_ascii_digit())
    {
        return None;
    }
    if c[end..].starts_with('(') {
        // Función (`lower(email)`): la columna es lo de dentro; subconsultas y `exists` se ignoran.
        if depth >= 2 || matches!(token, "exists" | "select" | "in") {
            return None;
        }
        return leading_column_at(&c[end + 1..], depth + 1);
    }
    let name = token.rsplit('.').next().unwrap_or(token).trim_matches('`');
    (!name.is_empty() && !matches!(name, "exists" | "select")).then(|| name.to_string())
}

fn columns_of(clause: &str, max: usize, splitters: &[&str]) -> Vec<String> {
    let mut cols: Vec<String> = Vec::new();
    for part in split_top(clause, splitters) {
        if let Some(col) = leading_column(part)
            && !cols.contains(&col)
        {
            cols.push(col);
        }
    }
    if cols.len() > max {
        cols.truncate(max);
        cols.push("…".into());
    }
    cols
}

const CLAUSE_ENDS: [&str; 7] = [
    " group by ",
    " order by ",
    " having ",
    " limit ",
    " union ",
    " for update",
    " lock in",
];

/// Texto de una cláusula desde `start` hasta la siguiente cláusula conocida.
fn clause_after<'a>(fp: &'a str, key: &str, ends: &[&str]) -> Option<&'a str> {
    let at = find_top(fp, key, 0)? + key.len();
    let end = ends
        .iter()
        .filter_map(|e| find_top(fp, e, at))
        .min()
        .unwrap_or(fp.len());
    Some(&fp[at..end])
}

/// Rasgos legibles de la consulta para distinguir clases con la misma etiqueta
/// (`select * · where customer_id, status · order created_at desc · limit`).
///
/// Es un resumen del fingerprint, no un parser SQL: ante algo raro devuelve menos rasgos, nunca falla.
pub fn shape(fp: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(rest) = fp.strip_prefix("select ")
        && let Some(i) = find_top(rest, " from ", 0)
    {
        let list = rest[..i].trim();
        let n = split_top(list, &[","]).len();
        parts.push(if list == "*" {
            "select *".into()
        } else if n == 1 && list.starts_with("count(") {
            "select count".into()
        } else if list.starts_with("distinct ") {
            format!("select distinct {n} col{}", if n == 1 { "" } else { "s" })
        } else {
            format!("select {n} col{}", if n == 1 { "" } else { "s" })
        });
    } else if let Some(rest) = fp.strip_prefix("update ")
        && let Some(set) = clause_after(rest, " set ", &[" where ", " order by ", " limit "])
    {
        let cols = columns_of(set, 4, &[","]);
        if !cols.is_empty() {
            parts.push(format!("set {}", cols.join(", ")));
        }
    } else if (fp.starts_with("insert ") || fp.starts_with("replace "))
        && let Some(open) = fp.find('(')
        && !fp[..open].contains(" select ")
        && let Some(close) = fp[open..].find(')')
    {
        let n = fp[open + 1..open + close].split(',').count();
        if !fp[open + 1..open + close].contains('?') {
            parts.push(format!("{n} col{}", if n == 1 { "" } else { "s" }));
        }
    }
    let joins = fp.matches(" join ").count();
    if joins > 0 {
        parts.push(format!("{joins} join{}", if joins == 1 { "" } else { "s" }));
    }
    if let Some(w) = clause_after(fp, " where ", &CLAUSE_ENDS) {
        let cols = columns_of(w, 4, &[" and ", " or "]);
        if !cols.is_empty() {
            parts.push(format!("where {}", cols.join(", ")));
        }
    }
    if let Some(g) = clause_after(
        fp,
        " group by ",
        &[" having ", " order by ", " limit ", " union "],
    ) {
        let cols = columns_of(g, 3, &[","]);
        if !cols.is_empty() {
            parts.push(format!("group {}", cols.join(", ")));
        }
    }
    if let Some(o) = clause_after(
        fp,
        " order by ",
        &[" limit ", " union ", " for update", " lock in"],
    ) {
        let items: Vec<String> = split_top(o, &[","])
            .into_iter()
            .take(2)
            .filter_map(|item| {
                let item = item.trim();
                let col = leading_column(item)?;
                Some(if item.ends_with(" desc") {
                    format!("{col} desc")
                } else {
                    col
                })
            })
            .collect();
        if !items.is_empty() {
            parts.push(format!("order {}", items.join(", ")));
        }
    }
    if find_top(fp, " limit ", 0).is_some() {
        parts.push("limit".into());
    }
    if find_top(fp, " union ", 0).is_some() {
        parts.push("union".into());
    }
    if fp.ends_with(" for update") {
        parts.push("for update".into());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_cases() {
        let cases = [
            (
                "SELECT * FROM t WHERE a=1 AND b IN (1,2) -- c\n LIMIT 5, 10",
                "select * from t where a=? and b in(?+) limit ?",
            ),
            (
                "select `T1`.x from `T1` where n not in ('a','b') limit 3 offset 4",
                "select `t1`.x from `t1` where n not in(?+) limit ?",
            ),
            ("use shop", "use ?"),
            ("INSERT INTO t VALUES (1,2)", "insert into t values(?+)"),
            (
                "select 'it''s -- not a comment' from t where x=-5.5e3",
                "select ? from t where x=-?",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(fingerprint(input), expected, "{input}");
        }
    }

    #[test]
    fn more_shapes() {
        assert_eq!(
            fingerprint("insert into t (a,b) values (1,'x'),(2,'y');"),
            "insert into t (a,b) values(?+)"
        );
        assert_eq!(fingerprint("select /* hint 5 */ 1 -- it's\n"), "select ?");
        assert_eq!(
            fingerprint("select a from t1 where b=0x1F and c=x'ab' and d=5abc"),
            "select a from t1 where b=? and c=? and d=5abc"
        );
        assert_eq!(
            fingerprint("select 1 # trailing 'quote\nfrom t"),
            "select ? from t"
        );
        assert_eq!(fingerprint("select \"a\\\"b\" from t"), "select ? from t");
        assert_eq!(
            fingerprint("update t set a=1 where id in ( 1 , 2 ,3 )"),
            "update t set a=? where id in(?+)"
        );
        assert_eq!(fingerprint("SELECT 1;;"), "select ?");
        assert_eq!(
            fingerprint("select * from t limit 10"),
            "select * from t limit ?"
        );
    }

    #[test]
    fn shapes_tell_apart_classes_with_the_same_label() {
        let cases = [
            (
                "select * from orders o join order_details d on d.order_id = o.id where o.customer_id = ? and o.status in(?+) order by o.created_at desc limit ?",
                "select * · 1 join · where customer_id, status · order created_at desc · limit",
            ),
            (
                "select * from orders o join order_details d on d.order_id = o.id where d.sku = ?",
                "select * · 1 join · where sku",
            ),
            (
                "select count(*) from orders where status = ? or status = ?",
                "select count · where status",
            ),
            (
                "select id, name, email from users where lower(email) = ? group by name order by name",
                "select 3 cols · where email · group name · order name",
            ),
            (
                "update stock set qty = qty - ?, updated_at = ? where sku = ?",
                "set qty, updated_at · where sku",
            ),
            ("insert into log_5 (a,b,c) values(?+)", "3 cols"),
            (
                "select a from t where id in (select id from u where x = ?) for update",
                "select 1 col · where id · for update",
            ),
            ("commit", ""),
            ("select 1", ""),
        ];
        for (fp, expected) in cases {
            assert_eq!(shape(fp), expected, "{fp}");
        }
        // Dos clases con la misma etiqueta quedan distinguibles.
        assert_ne!(shape(cases[0].0), shape(cases[1].0));
        assert_eq!(abstract_label(cases[0].0), abstract_label(cases[1].0));
    }

    #[test]
    fn tables_of_lists_every_table_not_just_three() {
        let fp = "select 1 from a join b join c join d join db.e where x in (select y from f)";
        assert_eq!(tables_of(fp), ["a", "b", "c", "d", "db.e", "f"]);
        assert_eq!(abstract_label(fp), "SELECT a b c");
        assert_eq!(tables_of("truncate table audit.events"), ["audit.events"]);
        assert!(tables_of("commit").is_empty());
    }

    #[test]
    fn ids_and_labels() {
        let fp = "select * from t where a=?";
        let id = class_id(fp);
        assert_eq!(id.len(), 18);
        assert!(
            id.starts_with("0x")
                && id[2..]
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase())
        );
        assert_eq!(
            abstract_label("select * from users u join db.orders o on 1"),
            "SELECT users db.orders"
        );
        assert_eq!(abstract_label("insert into `a` values(?+)"), "INSERT a");
        assert_eq!(abstract_label("commit"), "COMMIT");
        assert_eq!(
            abstract_label("select 1 from a join b join c join d join e"),
            "SELECT a b c"
        );
    }
}
