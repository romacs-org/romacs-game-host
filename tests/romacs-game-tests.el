;;; romacs-game-tests.el --- Game input profiles  -*- lexical-binding: t; -*-

(require 'ert)
(require 'romacs-game)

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
      (romacs-game-set-keys 'doom '(("C-g" . left)))
      (should-error (romacs-game-apply-doom-keys) :type 'user-error))))

(provide 'romacs-game-tests)
;;; romacs-game-tests.el ends here
