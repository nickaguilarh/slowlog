//! Columna numérica compacta: enteros `u32`, tiempos en microsegundos `u32` o `f64` solo si hace falta.
//!
//! Las columnas pasan por si solas a la representación más ancha cuando llega un valor que no cabe, y
//! `get` devuelve siempre el mismo `f64` que se parseó (`NaN` = la entrada no traía esa métrica).

const ABSENT: u32 = u32::MAX;
const LIMIT: f64 = ABSENT as f64;

#[derive(Debug, Clone)]
pub enum Column {
    /// Enteros no negativos (filas, bytes, contadores).
    Int(Vec<u32>),
    /// Valores con hasta 6 decimales (`Query_time: 0.000710`) como microsegundos exactos.
    Micros(Vec<u32>),
    Float(Vec<f64>),
}

impl Default for Column {
    fn default() -> Self {
        Column::Int(Vec::new())
    }
}

fn as_int(v: f64) -> Option<u32> {
    ((0.0..LIMIT).contains(&v) && v.fract() == 0.0).then_some(v as u32)
}

fn as_micros(v: f64) -> Option<u32> {
    if v.is_nan() || v < 0.0 {
        return None;
    }
    let m = (v * 1e6).round();
    (m < LIMIT && m / 1e6 == v).then_some(m as u32)
}

impl Column {
    pub fn len(&self) -> usize {
        match self {
            Column::Int(v) | Column::Micros(v) => v.len(),
            Column::Float(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn get(&self, i: usize) -> f64 {
        match self {
            Column::Int(v) => {
                let x = v[i];
                if x == ABSENT { f64::NAN } else { f64::from(x) }
            }
            Column::Micros(v) => {
                let x = v[i];
                if x == ABSENT {
                    f64::NAN
                } else {
                    f64::from(x) / 1e6
                }
            }
            Column::Float(v) => v[i],
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = f64> + '_ {
        (0..self.len()).map(|i| self.get(i))
    }

    /// Bytes ocupados por los datos.
    pub fn bytes(&self) -> usize {
        match self {
            Column::Int(v) | Column::Micros(v) => v.capacity() * 4,
            Column::Float(v) => v.capacity() * 8,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Column::Int(_) => "u32",
            Column::Micros(_) => "µs u32",
            Column::Float(_) => "f64",
        }
    }

    /// Añade `n` valores ausentes.
    pub fn fill_absent(&mut self, n: usize) {
        match self {
            Column::Int(v) | Column::Micros(v) => v.resize(v.len() + n, ABSENT),
            Column::Float(v) => v.resize(v.len() + n, f64::NAN),
        }
    }

    /// Intenta añadir todos los valores en la representación actual; no toca nada si alguno no cabe.
    fn try_extend(&mut self, vals: &[f64]) -> bool {
        match self {
            Column::Int(v) => {
                if !vals.iter().all(|x| x.is_nan() || as_int(*x).is_some()) {
                    return false;
                }
                v.extend(vals.iter().map(|x| as_int(*x).unwrap_or(ABSENT)));
            }
            Column::Micros(v) => {
                if !vals.iter().all(|x| x.is_nan() || as_micros(*x).is_some()) {
                    return false;
                }
                v.extend(vals.iter().map(|x| as_micros(*x).unwrap_or(ABSENT)));
            }
            Column::Float(v) => v.extend_from_slice(vals),
        }
        true
    }

    fn widen(&mut self) {
        match self {
            Column::Int(v) => {
                let micros: Option<Vec<u32>> = v
                    .iter()
                    .map(|&x| {
                        if x == ABSENT {
                            Some(ABSENT)
                        } else {
                            x.checked_mul(1_000_000).filter(|m| *m != ABSENT)
                        }
                    })
                    .collect();
                *self = match micros {
                    Some(m) => Column::Micros(m),
                    None => Column::Float(self.iter().collect()),
                };
            }
            Column::Micros(_) => *self = Column::Float(self.iter().collect()),
            Column::Float(_) => {}
        }
    }

    /// Añade valores (`NaN` = ausente), ensanchando la columna si hace falta.
    pub fn extend_f64(&mut self, vals: &[f64]) {
        // Una columna vacía elige la representación más estrecha que sirva para estos valores.
        if self.is_empty() {
            *self = if vals.iter().all(|x| x.is_nan() || as_int(*x).is_some()) {
                Column::Int(Vec::with_capacity(vals.len()))
            } else if vals.iter().all(|x| x.is_nan() || as_micros(*x).is_some()) {
                Column::Micros(Vec::with_capacity(vals.len()))
            } else {
                Column::Float(Vec::with_capacity(vals.len()))
            };
        }
        while !self.try_extend(vals) {
            self.widen();
        }
    }

    pub fn shrink_to_fit(&mut self) {
        match self {
            Column::Int(v) | Column::Micros(v) => v.shrink_to_fit(),
            Column::Float(v) => v.shrink_to_fit(),
        }
    }

    /// Reordena las filas: `runs` son tramos `(inicio, largo)` en el orden nuevo.
    pub fn reorder(&mut self, runs: &[(usize, usize)]) {
        match self {
            Column::Int(v) | Column::Micros(v) => reorder_vec(v, runs),
            Column::Float(v) => reorder_vec(v, runs),
        }
    }
}

/// Reconstruye `v` concatenando los tramos indicados.
pub fn reorder_vec<T: Copy>(v: &mut Vec<T>, runs: &[(usize, usize)]) {
    let mut out = Vec::with_capacity(v.len());
    for &(start, len) in runs {
        out.extend_from_slice(&v[start..start + len]);
    }
    *v = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_narrowest_representation_and_roundtrips_exactly() {
        let mut ints = Column::default();
        ints.extend_f64(&[0.0, 5.0, f64::NAN, 4_000_000_000.0]);
        assert_eq!(ints.kind(), "u32");
        assert!(ints.get(2).is_nan() && ints.get(3) == 4_000_000_000.0);

        let mut times = Column::default();
        let parsed: Vec<f64> = ["0.000710", "0.5", "12.345678", "0.000001"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        times.extend_f64(&parsed);
        assert_eq!(times.kind(), "µs u32");
        for (i, v) in parsed.iter().enumerate() {
            assert_eq!(times.get(i), *v, "debe devolver el mismo f64 parseado");
        }
    }

    #[test]
    fn widens_when_a_value_does_not_fit() {
        let mut c = Column::default();
        c.extend_f64(&[1.0, 2.0]);
        c.extend_f64(&[0.25]); // decimal: enteros -> microsegundos
        assert_eq!(c.kind(), "µs u32");
        assert_eq!((c.get(0), c.get(2)), (1.0, 0.25));
        c.extend_f64(&[1.0 / 3.0]); // sin representación exacta: f64
        assert_eq!(c.kind(), "f64");
        assert_eq!((c.get(1), c.get(3)), (2.0, 1.0 / 3.0));
        let mut big = Column::default();
        big.extend_f64(&[3.0]);
        big.extend_f64(&[5_000_000_000.0]);
        assert_eq!(big.kind(), "f64");
        assert_eq!(big.get(1), 5_000_000_000.0);
    }

    #[test]
    fn absent_values_and_reorder() {
        let mut c = Column::default();
        c.fill_absent(2);
        c.extend_f64(&[7.0, 8.0]);
        assert!(c.get(0).is_nan());
        c.reorder(&[(2, 2), (0, 2)]);
        assert_eq!((c.get(0), c.get(1)), (7.0, 8.0));
        assert!(c.get(3).is_nan());
        assert_eq!(c.len(), 4);
    }
}
