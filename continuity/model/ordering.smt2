; Abstract ordering lemmas for arbitrary f and unbounded finite histories.
; A counterexample to any obligation reaches bad. Strict positive integers
; represent ballot order. Zero is the absent ballot.
(set-logic HORN)
(declare-rel bad ())
(declare-var f Int)
(declare-var common Int)
(declare-var b Int)
(declare-var c Int)
(declare-var p Int)
(declare-var a Int)
(declare-var k Int)
(declare-var seen Bool)
(declare-var prior Int)
(declare-var d Int)
(declare-var retained Bool)
(declare-var added Bool)

; If successful sets overlap only in faulty members, their union cannot fit.
; Use lower bounds on distinct votes, even for asymmetric phase sizes.
(define-fun prepare ((x Int)) Int (+ (* 2 x) 1))
(define-fun accept ((x Int)) Int (+ (* 2 x) 1))
(rule (=> (and (>= f 1) (>= common 0) (<= common f)
               (<= (- (+ (prepare f) (accept f)) common) (+ (* 3 f) 1))) bad))

; Track an arbitrary correct witness in that intersection. Fields are the
; two fixed ballots b < c, current promise, last accepted, ever accepted b,
; and the last accepted ballot reported when promising c (-1 until then).
(declare-rel slot (Int Int Int Int Bool Int))
(rule (=> (and (> b 0) (> c b)) (slot b c 0 0 false (- 1))))
; Conditional promise replaces the head and carries the last acceptance.
(rule (=> (and (slot b c p a seen prior) (> k p))
          (slot b c k a seen (ite (= k c) a prior))))
; A successful accept must still own its exact promise. Repeating the
; same accept is a harmless overapproximation under ballot uniqueness.
(rule (=> (and (slot b c p a seen prior) (> p 0))
          (slot b c p p (or seen (= p b)) prior)))
; This includes schedules where an observer learns of b's quorum late.
(rule (=> (and (slot b c p a true prior) (>= prior 0)
               (or (< prior b) (>= prior c))) bad))

; Fix one fact from a decision at b. Every intermediate accepted proposal
; must itself have passed prepare. The intersection lemma above supplies
; one predecessor in [b,c). The selected maximum d is at least that high.
; Authentication and honest clients ensure d is an issued lower proposal.
(declare-rel proposal (Int Int Bool))
(rule (=> (> b 0) (proposal b b true)))
; A proposal below b need not know the fact, including the empty state.
(rule (=> (and (> b 0) (>= d 0) (< d b)) (proposal b d false)))
(rule (=> (and (slot b c p a true prior) (>= prior 0)
               (proposal b d retained) (>= d prior) (< d c))
          (proposal b c (or retained added))))
(rule (=> (and (proposal b c false) (> c b)) bad))
(query bad)
