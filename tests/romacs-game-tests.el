;;; romacs-game-tests.el --- Game input profiles  -*- lexical-binding: t; -*-

(require 'ert)
(require 'romacs-game)
(require 'romacs-game-hoi4)

(defvar romacs-doom-key-remaps)

(ert-deftest romacs-game-profiles-are-independent ()
  (let ((romacs-game-key-profiles (copy-tree romacs-game-key-profiles)))
    (romacs-game-set-keys 'other '(("C-h" . left) ("C-l" . right)))
    (should (equal (romacs-game-bindings 'other) '(("C-h" . left) ("C-l" . right))))
    (should (eq (cdr (assoc "C-f" (romacs-game-bindings 'hoi4))) 'right))
    (should-error (romacs-game-bindings 'unknown) :type 'user-error)
    (dolist (bad '(nil (("C-a" . left) ("C-a" . up)) (("C-b" . nowhere))
                    (("C-p C-f" . up)) (("C-B" . right))))
      (should-error (romacs-game-set-keys 'other bad) :type 'user-error))
    (should (eq (cdr (assoc "C-h" (romacs-game-bindings 'other))) 'left))))

(ert-deftest romacs-game-reserves-control-in-game-only ()
  (let ((romacs-doom-key-remaps '(("KeyZ" . "Space"))))
    (with-temp-buffer
      (should-error (romacs-game-apply-doom-keys) :type 'user-error)
      (setq major-mode 'romacs-doom-mode)
      (romacs-game-apply-doom-keys)
      (should (local-variable-p 'romacs-doom-key-remaps))
      (dolist (key '("ControlLeft" "ControlRight"))
        (should (equal (assoc key romacs-doom-key-remaps) (list key))))
      (should (equal (cdr (assoc '(control "KeyF") romacs-doom-key-remaps)) "ArrowRight"))
      (should (equal (cdr (assoc "KeyZ" romacs-doom-key-remaps)) "Space")))
    (should (equal romacs-doom-key-remaps '(("KeyZ" . "Space"))))))

(ert-deftest romacs-game-doom-reapply ()
  (let ((romacs-game-key-profiles (copy-tree romacs-game-key-profiles))
        (romacs-doom-key-remaps nil))
    (with-temp-buffer
      (setq major-mode 'romacs-doom-mode)
      (romacs-game-apply-doom-keys)
      (romacs-game-set-keys 'doom '(("C-h" . left)))
      (romacs-game-apply-doom-keys)
      (should (equal romacs-doom-key-remaps
                     '(("ControlLeft") ("ControlRight") ((control "KeyH") . "ArrowLeft"))))
      (let ((before (copy-tree romacs-doom-key-remaps)))
        (dolist (bindings '((("h" . left)) (("C-f" . "w")) (("C-f" . mouse-1))))
          (romacs-game-set-keys 'doom bindings)
          (should-error (romacs-game-apply-doom-keys) :type 'user-error)
          (should (equal romacs-doom-key-remaps before)))))))

(ert-deftest romacs-game-profile-physical-rules ()
  (let ((romacs-game-key-profiles nil))
    (romacs-game-set-keys 'example
      '(("w" . "7") ("2" . "RET") ("SPC" . "f12") ("ArrowLeft" . "KeyD")
        ("C-d" . "mouse-5") ("C-b" . left) ("F1" . "ESC") ("a" . "ShiftLeft")))
    (should (equal (romacs-game-key-remaps 'example)
                   '(("ControlLeft") ("ControlRight")
                     ("KeyW" . "Digit7") ("Digit2" . "Enter") ("Space" . "F12")
                     ("ArrowLeft" . "KeyD") ((control "KeyD") . 5)
                     ((control "KeyB") . "ArrowLeft") ("F1" . "Escape")
                     ("KeyA" . "ShiftLeft"))))))

(ert-deftest romacs-game-rejects-invalid-profiles-before-replacement ()
  (let ((romacs-game-key-profiles nil))
    (romacs-game-set-keys 'sample '(("w" . down)))
    (dolist (bad '((("w" . "a") ("KeyW" . "b")) (("SPC" . up) ("Space" . down))
                   (("C-c" . right)) (("C-[" . "a")) (("C-g" . "g")) (("C-x" . "x"))
                   (("ControlLeft" . "x")) (("mouse-1" . up)) (("a" . "KeyAA"))
                   (("a" . mouse-6)) (("a" . "mouse-0")) (("a" . 1))
                   (("a" . "C-b")) (("a" . "F13")) (("a" . nil)) (("a" "w"))))
      (should-error (romacs-game-set-keys 'sample bad) :type 'user-error)
      (should (equal (romacs-game-bindings 'sample) '(("w" . down)))))))

(ert-deftest romacs-game-native-hoi4-still-needs-four-control-arrows ()
  (let ((romacs-game-key-profiles nil))
    (dolist (binding '(("f" . right) ("C-f" . mouse-1) ("C-f" . "d")))
      (romacs-game-set-keys 'hoi4
        (cons binding '(("C-b" . left) ("C-p" . up) ("C-n" . down))))
      (should-error (romacs-game-hoi4--chords (romacs-game-bindings 'hoi4))
                    :type 'user-error))))

(provide 'romacs-game-tests)
;;; romacs-game-tests.el ends here
