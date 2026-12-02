import Std.Tactic

/-! Integer lemma used by the offline domestic fee-window experiment.
The arguments are the nonnegative scaled numerators before the common division.
The Rust verifier separately requires every coefficient to be at most D so that
an unsigned 64-bit input cannot saturate any priced term. -/
namespace Botho.Research.FeeWindow

abbrev D : Nat := 315360000000000

structure Numerators where
  holding : Nat
  inputCapital : Nat
  outputCapital : Nat

def price (t : Numerators) : Nat :=
  max (t.holding / D) (t.inputCapital / D - t.outputCapital / D)

def numerator (t : Numerators) : Nat :=
  max t.holding (t.inputCapital - t.outputCapital)

theorem scaled_numerator (v h i o : Nat) :
    numerator ⟨v*h,v*i,v*o⟩ = v * max h (i-o) := by
  simp only [numerator, ← Nat.mul_sub]
  by_cases le : h ≤ i-o
  · rw [Nat.max_eq_right le, Nat.max_eq_right (Nat.mul_le_mul_left v le)]
  · have h' : i-o ≤ h := by omega
    rw [Nat.max_eq_left h', Nat.max_eq_left (Nat.mul_le_mul_left v h')]

theorem cap_inactive (v c : Nat) (hv : v ≤ 2^64-1) (hc : c ≤ D) :
    v*c/D ≤ 2^64-1 := by
  have h := Nat.mul_le_mul_left v hc
  simp only [D] at *
  omega

theorem per_input (t : Numerators) :
    price t * D ≤ numerator t + (D - 1) ∧
    numerator t ≤ price t * D + (D - 1) := by
  rcases t with ⟨h, i, o⟩
  simp only [price, numerator, D]
  omega

theorem zero_numerator (t : Numerators) (h : numerator t = 0) : price t = 0 := by
  have := (per_input t).1
  simp only [D] at *
  omega

theorem aggregate (ts : List Numerators) :
    (ts.map price).sum * D ≤ (ts.map numerator).sum + ts.length * (D - 1) ∧
    (ts.map numerator).sum ≤ (ts.map price).sum * D + ts.length * (D - 1) := by
  induction ts with
  | nil => simp
  | cons t tail ih =>
    have h := per_input t
    constructor
    · simpa only [List.map_cons, List.sum_cons, List.length_cons, Nat.succ_mul,
        Nat.add_mul, Nat.one_mul, Nat.add_assoc, Nat.add_comm, Nat.add_left_comm]
        using Nat.add_le_add h.1 ih.1
    · simpa only [List.map_cons, List.sum_cons, List.length_cons, Nat.succ_mul,
        Nat.add_mul, Nat.one_mul, Nat.add_assoc, Nat.add_comm, Nat.add_left_comm]
        using Nat.add_le_add h.2 ih.2

/-- Include only inputs whose public maximum coefficient is nonzero at some height.
Inputs remaining in the list may have zero charge at the particular height under review.
The caller bounds the sum of actual numerators by the two public weighted sums. -/
theorem bucket_membership (ts : List Numerators) (lo hi nmin nmax : Nat)
    (hmin : nmin ≤ (ts.map numerator).sum) (hmax : (ts.map numerator).sum ≤ nmax)
    (hl : lo = 0 ∨ (lo + (ts.length - 1)) * D ≤ nmin)
    (hh : ts.length - 1 ≤ hi)
    (hu : nmax ≤ (hi - (ts.length - 1)) * D) :
    lo ≤ (ts.map price).sum ∧ (ts.map price).sum ≤ hi := by
  have := aggregate ts
  cases ts with
  | nil => simp_all [D] <;> omega
  | cons t rest =>
    simp only [List.length_cons, Nat.add_one_sub_one, D] at *
    omega

#print axioms scaled_numerator
#print axioms cap_inactive
#print axioms zero_numerator
#print axioms bucket_membership
end Botho.Research.FeeWindow
