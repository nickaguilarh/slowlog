//! Estadísticas ponderadas por atributo.
//!
//! El peso de una fila es cuántas ejecuciones reales representa (1 salvo en logs muestreados).

/// Resumen de un atributo numérico.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MetricStats {
    /// Suma de pesos (ejecuciones que traían el atributo).
    pub count: u64,
    /// Filas realmente registradas.
    pub samples: u64,
    pub total: f64,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub p95: f64,
    pub median: f64,
    /// Desviación típica poblacional ponderada.
    pub stddev: f64,
    /// Varianza poblacional ponderada.
    pub variance: f64,
}

impl MetricStats {
    /// Varianza / media (V/M).
    pub fn vm(&self) -> f64 {
        if self.mean == 0.0 {
            0.0
        } else {
            self.variance / self.mean
        }
    }

    pub fn aggregate(&self, name: &str) -> Option<f64> {
        Some(match name {
            "sum" => self.total,
            "avg" => self.mean,
            "max" => self.max,
            "min" => self.min,
            "p95" => self.p95,
            "median" => self.median,
            "stddev" => self.stddev,
            "count" => self.count as f64,
            "vm" => self.vm(),
            _ => return None,
        })
    }
}

/// Percentil ponderado: primer valor cuyo peso acumulado ≥ ceil(fracción × peso_total).
/// `pairs` debe venir ordenado por valor.
pub fn weighted_percentile(pairs: &[(f64, u32)], count: u64, fraction: f64) -> f64 {
    if count == 0 || pairs.is_empty() {
        return 0.0;
    }
    let target = (fraction * count as f64).ceil() as u64;
    let mut seen = 0u64;
    for &(value, weight) in pairs {
        seen += u64::from(weight);
        if seen >= target {
            return value;
        }
    }
    pairs[pairs.len() - 1].0
}

/// Calcula el resumen; reordena `pairs` (valor, peso).
pub fn compute(pairs: &mut [(f64, u32)]) -> MetricStats {
    compute_with(pairs, false)
}

/// Como [`compute`], pero ordena en paralelo (para vectores de cientos de miles de filas).
pub fn compute_par(pairs: &mut [(f64, u32)]) -> MetricStats {
    compute_with(pairs, true)
}

fn compute_with(pairs: &mut [(f64, u32)], parallel: bool) -> MetricStats {
    if pairs.is_empty() {
        return MetricStats::default();
    }
    let mut count = 0u64;
    let mut total = 0.0;
    let mut sumsq = 0.0;
    let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(value, weight) in pairs.iter() {
        let w = f64::from(weight);
        count += u64::from(weight);
        total += value * w;
        sumsq += value * value * w;
        min = min.min(value);
        max = max.max(value);
    }
    if parallel {
        use rayon::slice::ParallelSliceMut;
        pairs.par_sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    } else {
        pairs.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    }
    let mean = if count > 0 { total / count as f64 } else { 0.0 };
    let variance = if count > 0 {
        (sumsq / count as f64 - mean * mean).max(0.0)
    } else {
        0.0
    };
    MetricStats {
        count,
        samples: pairs.len() as u64,
        total,
        min,
        max,
        mean,
        p95: weighted_percentile(pairs, count, 0.95),
        median: weighted_percentile(pairs, count, 0.5),
        stddev: variance.sqrt(),
        variance,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_values_from_the_spec() {
        // Pesos 20/20/1 con Query_time 0.1/0.3/0.6.
        let mut pairs = vec![(0.1, 20), (0.3, 20), (0.6, 1)];
        let s = compute(&mut pairs);
        assert_eq!(s.count, 41);
        assert_eq!(s.samples, 3);
        assert!((s.total - 8.60).abs() < 1e-12);
        assert!((s.mean - 0.20976).abs() < 1e-5);
        assert_eq!(s.p95, 0.3);
        assert_eq!(s.median, 0.3);
        assert!((s.vm() - 0.06).abs() < 0.005, "{}", s.vm());
        assert_eq!((s.min, s.max), (0.1, 0.6));
    }

    #[test]
    fn unweighted_basics() {
        let mut pairs: Vec<(f64, u32)> = (1..=100).map(|v| (f64::from(v), 1)).collect();
        let s = compute(&mut pairs);
        assert_eq!(s.p95, 95.0);
        assert_eq!(s.median, 50.0);
        assert!((s.stddev - 28.866).abs() < 1e-3);
        assert_eq!(compute(&mut []), MetricStats::default());
    }
}
