use core::cmp::Ordering;

/// The distinct scale actions of Morph's five charges and two orientations.
/// These order optional room, not the severity or authority of a gate.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Station {
    InverseSupersilver,
    InverseGolden,
    InverseSupergolden,
    InversePlastic,
    Unity,
    Plastic,
    Supergolden,
    Golden,
    Supersilver,
}

impl Station {
    pub const ALL: [Self; 9] = [
        Self::InverseSupersilver,
        Self::InverseGolden,
        Self::InverseSupergolden,
        Self::InversePlastic,
        Self::Unity,
        Self::Plastic,
        Self::Supergolden,
        Self::Golden,
        Self::Supersilver,
    ];

    pub(crate) fn fits(self, numerator: u32, denominator: u32) -> bool {
        self.compare(numerator.into(), denominator).is_ge()
    }

    /// Round down and clip to this owner's ceiling. Quantization and clipping
    /// are not reversible even when the underlying scale factors are.
    pub(crate) fn apply(self, units: u32, ceiling: u32) -> u32 {
        if self == Self::Unity || units == 0 {
            return units.min(ceiling);
        }
        let mut low = 0;
        let mut high = u64::from(ceiling).min(3 * u64::from(units)) + 1;
        while high - low > 1 {
            let middle = low + (high - low) / 2;
            if self.compare(middle, units).is_gt() {
                high = middle;
            } else {
                low = middle;
            }
        }
        u32::try_from(low).expect("the result does not exceed the u32 ceiling")
    }

    fn compare(self, numerator: u64, denominator: u32) -> Ordering {
        let (charge, reciprocal) = match self {
            Self::InverseSupersilver => (-2, false),
            Self::InverseGolden => (2, true),
            Self::InverseSupergolden => (-1, false),
            Self::InversePlastic => (1, true),
            Self::Unity => return numerator.cmp(&u64::from(denominator)),
            Self::Plastic => (1, false),
            Self::Supergolden => (-1, true),
            Self::Golden => (2, false),
            Self::Supersilver => (-2, true),
        };
        let n = i128::from(numerator);
        let d = i128::from(denominator);
        // Both polynomials have one positive root. The sign compares n/d
        // with that root. Here n <= 3*u32::MAX, so the cubes fit i128.
        let charge_term = if reciprocal {
            charge * n * n * d
        } else {
            -charge * n * d * d
        };
        (n * n * n + charge_term).cmp(&(d * d * d))
    }
}
