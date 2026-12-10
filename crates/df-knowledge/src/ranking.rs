use std::cmp::Ordering;

/// Explicit admission and selected-output limits chosen by the owning caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RankingLimits {
    pub candidates: usize,
    pub selected: usize,
    pub bytes: usize,
    pub tokens: usize,
}

/// Selected-candidate costs in the caller's canonical projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CandidateCost {
    pub bytes: usize,
    pub tokens: usize,
}

/// The owning authority supplies canonical records and current policy.
///
/// Batch validation must recheck source, index, observer and access generations.
/// Authorization runs before cost or comparison. Comparisons must be pure,
/// deterministic and form a total order; Greater means the left candidate is
/// preferred. Invalid semantic scores must return a typed owner error.
pub trait RankingOwner {
    type Request;
    type Basis;
    type Batch;
    type Candidate;
    type Error;

    fn candidates<'a>(&self, batch: &'a Self::Batch) -> &'a [Self::Candidate];

    fn validate_batch(
        &self,
        request: &Self::Request,
        basis: &Self::Basis,
        batch: &Self::Batch,
    ) -> Result<(), Self::Error>;

    fn authorize_candidate(
        &self,
        request: &Self::Request,
        basis: &Self::Basis,
        candidate: &Self::Candidate,
    ) -> Result<bool, Self::Error>;

    fn validate_candidate(
        &self,
        request: &Self::Request,
        basis: &Self::Basis,
        candidate: &Self::Candidate,
    ) -> Result<(), Self::Error>;

    fn candidate_cost(
        &self,
        request: &Self::Request,
        candidate: &Self::Candidate,
    ) -> Result<CandidateCost, Self::Error>;

    fn compare_candidates(
        &self,
        request: &Self::Request,
        basis: &Self::Basis,
        left: &Self::Candidate,
        right: &Self::Candidate,
    ) -> Result<Ordering, Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum RankingError<E> {
    CandidateCapacity,
    ByteCapacity,
    TokenCapacity,
    AllocationCapacity,
    Owner(E),
}

/// Borrowed selected canonical records and the exact current basis.
///
/// This value does not authorize later commit or disclosure. The session owner
/// must recheck its current source/access/basis before either operation.
pub struct RankedCandidates<'a, B, C> {
    basis: &'a B,
    candidates: Vec<&'a C>,
}

impl<'a, B, C> RankedCandidates<'a, B, C> {
    pub fn basis(&self) -> &'a B {
        self.basis
    }

    pub fn candidates(&self) -> &[&'a C] {
        &self.candidates
    }
}

/// Ranking result using the owning caller's canonical record and error types.
pub type RankingResult<'a, O> = Result<
    RankedCandidates<'a, <O as RankingOwner>::Basis, <O as RankingOwner>::Candidate>,
    RankingError<<O as RankingOwner>::Error>,
>;

/// Reauthorize and rank a bounded batch without cloning or changing its basis.
///
/// Equal policy comparisons retain input order. A failed admission, owner check
/// or selected prefix budget returns no successful partial result. Stable merge
/// ordering performs O(n log n) comparisons over authorized candidates; the
/// caller must select an admission cap within its decision work budget.
pub fn rank_candidates<'a, O: RankingOwner>(
    owner: &O,
    request: &O::Request,
    basis: &'a O::Basis,
    batch: &'a O::Batch,
    limits: RankingLimits,
) -> RankingResult<'a, O> {
    let candidates = owner.candidates(batch);
    if candidates.len() > limits.candidates {
        return Err(RankingError::CandidateCapacity);
    }
    owner
        .validate_batch(request, basis, batch)
        .map_err(RankingError::Owner)?;
    let mut selected: Vec<&O::Candidate> = Vec::new();
    selected
        .try_reserve_exact(candidates.len())
        .map_err(|_| RankingError::AllocationCapacity)?;
    for candidate in candidates {
        if !owner
            .authorize_candidate(request, basis, candidate)
            .map_err(RankingError::Owner)?
        {
            continue;
        }
        owner
            .validate_candidate(request, basis, candidate)
            .map_err(RankingError::Owner)?;
        selected.push(candidate);
    }
    stable_merge_sort_desc(owner, request, basis, &mut selected)?;
    selected.truncate(limits.selected);
    let mut bytes = 0_usize;
    let mut tokens = 0_usize;
    for candidate in &selected {
        let cost = owner
            .candidate_cost(request, candidate)
            .map_err(RankingError::Owner)?;
        bytes = bytes
            .checked_add(cost.bytes)
            .filter(|value| *value <= limits.bytes)
            .ok_or(RankingError::ByteCapacity)?;
        tokens = tokens
            .checked_add(cost.tokens)
            .filter(|value| *value <= limits.tokens)
            .ok_or(RankingError::TokenCapacity)?;
    }
    Ok(RankedCandidates {
        basis,
        candidates: selected,
    })
}

/// Fallible stable descending merge sort: higher-ranked candidates come first,
/// and `Ordering::Equal` retains earlier input order.
fn stable_merge_sort_desc<'a, O: RankingOwner>(
    owner: &O,
    request: &O::Request,
    basis: &'a O::Basis,
    items: &mut Vec<&'a O::Candidate>,
) -> Result<(), RankingError<O::Error>> {
    let len = items.len();
    if len <= 1 {
        return Ok(());
    }
    let mut scratch: Vec<&'a O::Candidate> = Vec::new();
    scratch
        .try_reserve_exact(len)
        .map_err(|_| RankingError::AllocationCapacity)?;
    let mut width = 1_usize;
    while width < len {
        scratch.clear();
        let mut start = 0_usize;
        while start < len {
            let mid = (start + width).min(len);
            let end = (mid + width).min(len);
            let mut left = start;
            let mut right = mid;
            while left < mid && right < end {
                if owner
                    .compare_candidates(request, basis, items[right], items[left])
                    .map_err(RankingError::Owner)?
                    == Ordering::Greater
                {
                    scratch.push(items[right]);
                    right += 1;
                } else {
                    scratch.push(items[left]);
                    left += 1;
                }
            }
            scratch.extend_from_slice(&items[left..mid]);
            scratch.extend_from_slice(&items[right..end]);
            start = end;
        }
        std::mem::swap(items, &mut scratch);
        width = width.saturating_mul(2);
    }
    Ok(())
}

/// Current native query/read/return authority for an owned immutable batch.
///
/// The owner uses canonical request/basis/record types and bounded native storage.
/// Query authorization precedes even the read: unauthorized queries must not learn
/// candidate identities, counts or diagnostics. Storage is bounded by the request
/// and caller limits and a native deadline. Returned rows are still untrusted.
/// Incomplete/stale/revoked/unqualified summaries must be refused or quarantined;
/// attributed text cannot become canonical facts, commands or Rules effects.
pub trait RetrievalOwner: RankingOwner {
    fn authorize_query(
        &self,
        request: &Self::Request,
        basis: &Self::Basis,
    ) -> Result<(), Self::Error>;

    fn read_batch<'a>(
        &'a self,
        request: &Self::Request,
        basis: &Self::Basis,
        limits: RankingLimits,
    ) -> Result<&'a Self::Batch, Self::Error>;

    fn authorize_return(
        &self,
        request: &Self::Request,
        basis: &Self::Basis,
        selected: &[&Self::Candidate],
    ) -> Result<(), Self::Error>;
}

/// Authorizes before querying, validates/ranks bounded rows, and reauthorizes
/// before exposing selected material. A late refusal returns no partial result.
/// A returned borrowed selection is not a later commit or disclosure grant.
pub fn retrieve_ranked<'a, Owner: RetrievalOwner>(
    owner: &'a Owner,
    request: &Owner::Request,
    basis: &'a Owner::Basis,
    limits: RankingLimits,
) -> RankingResult<'a, Owner> {
    owner
        .authorize_query(request, basis)
        .map_err(RankingError::Owner)?;
    let read = owner.read_batch(request, basis, limits);
    owner
        .authorize_query(request, basis)
        .map_err(RankingError::Owner)?;
    let batch = read.map_err(RankingError::Owner)?;
    let result = rank_candidates(owner, request, basis, batch, limits);
    let selected = match &result {
        Ok(selected) => selected.candidates(),
        Err(_) => &[],
    };
    owner
        .authorize_return(request, basis, selected)
        .map_err(RankingError::Owner)?;
    result
}
