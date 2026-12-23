"""The judgement on poses whose answer is known: `python -m unittest` in this folder."""
import unittest

import numpy as np

import judge
import scans
from parts import PARTS, PITCHES, SYMMETRIES, TURNS, scale, turn

class Judgement(unittest.TestCase):
    def verdict(self, name, R=np.eye(3), t=np.zeros(3)):
        case = scans.build(name)
        r, back = R @ case.R.T, t - R @ case.R.T @ case.t
        return judge.verdict(case, judge.error(case, r, back))

    def test_true_place_and_symmetry_are_right_and_others_are_not(self):
        for part in scans.PARTS:
            self.assertEqual(self.verdict(f'{part}.1.full.mid'), 'RIGHT')
            self.assertEqual(self.verdict(f'{part}.1.full.mid', t=np.array([0, .8 * scale(part), 0])), 'between')
            self.assertEqual(self.verdict(f'{part}.1.full.mid', t=np.array([0, 1.2 * scale(part), 0])), 'WRONG')
            for R, t in SYMMETRIES.get(part, []):
                self.assertEqual(self.verdict(f'{part}.1.full.mid', R, t), 'RIGHT')
        self.assertEqual(self.verdict('shaft.1.full.mid', turn([33, 0, 0]).as_matrix()), 'RIGHT')
        self.assertEqual(self.verdict('shaft_key.1.full.mid', turn([33, 0, 0]).as_matrix()), 'WRONG')

    def test_symmetries_map_a_part_onto_itself_and_near_ones_do_not(self):
        def left(part, R, t):
            whole = PARTS[part](96)
            return (whole - whole.transform(np.c_[R, t])).volume() / whole.volume()
        for part, moves in SYMMETRIES.items():
            for move in moves:
                self.assertLess(left(part, *move), 1e-4, part)
        for part, moves in TURNS.items():
            for axis, by in moves:
                R, c = turn(np.eye(3)[axis] * by).as_matrix(), scans.frame(part)[2]
                self.assertGreater(left(part, R, c - R @ c), 1e-6, part)
        for part, moves in PITCHES.items():
            for axis, by in moves:
                self.assertGreater(left(part, np.eye(3), np.eye(3)[axis] * by), 1e-6, part)

if __name__ == '__main__':
    unittest.main()
