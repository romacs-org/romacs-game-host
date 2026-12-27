;;; romacs-game-input-tests.el --- In-buffer game controls  -*- lexical-binding: t; -*-

(require 'ert)
(require 'cl-lib)
(require 'romacs-game-input
         (expand-file-name "../lisp/romacs-game-input.el"
                           (file-name-directory (or load-file-name buffer-file-name))))

(defvar romacs-game-input-tests--sent nil)

(defmacro romacs-game-input-tests--with-game (profile &rest body)
  (declare (indent 1))
  `(save-window-excursion
     (with-temp-buffer
       (switch-to-buffer (current-buffer))
       (let ((romacs-game-input-tests--sent nil)
             (romacs-game-key-profiles (copy-tree romacs-game-key-profiles)))
         (cl-letf (((symbol-function 'romacs-game--send)
                    (lambda (message) (push message romacs-game-input-tests--sent))))
           (setq-local romacs-game--surface 42)
           (romacs-game-input-enable ,profile)
           (unwind-protect (progn ,@body)
             (romacs-game-input-reset)))))))

(defun romacs-game-input-tests--keys (&rest keys)
  (dolist (key keys)
    (apply romacs-key-edge-function key)))

(defun romacs-game-input-tests--edges ()
  (mapcar (lambda (message)
            (should (equal (alist-get 'type message) "key"))
            (list (alist-get 'code message) (alist-get 'pressed message)))
          (reverse romacs-game-input-tests--sent)))

(ert-deftest romacs-game-input-release-orders ()
  (romacs-game-input-tests--with-game 'hoi4
    (romacs-game-input-tests--keys
     '("ControlLeft" t nil (control)) '("KeyF" t nil (control))
     '("KeyF" t t (control)) '("KeyF" t nil (control))
     '("ControlLeft" nil nil nil) '("KeyF" t t nil) '("KeyF" nil nil nil)
     '("ControlRight" t nil (control)) '("KeyB" t nil (control))
     '("KeyB" nil nil (control)) '("ControlRight" nil nil nil)
     '("KeyB" nil nil nil))
    (should (equal (romacs-game-input-tests--edges)
                   '(("ArrowRight" t) ("ArrowRight" :false)
                     ("ArrowLeft" t) ("ArrowLeft" :false))))
    (should (equal (json-serialize (car romacs-game-input-tests--sent))
                   "{\"type\":\"key\",\"code\":\"ArrowLeft\",\"pressed\":false}"))))

(ert-deftest romacs-game-input-direction-combinations ()
  (romacs-game-input-tests--with-game 'hoi4
    (romacs-game-input-tests--keys
     '("KeyP" t nil (control)) '("KeyF" t nil (control))
     '("ArrowUp" t nil nil) '("KeyP" nil nil nil) '("KeyF" nil nil nil)
     '("KeyN" t nil (control)) '("ArrowUp" nil nil (control)) '("KeyN" nil nil nil))
    (should (equal (romacs-game-input-tests--edges)
                   '(("ArrowUp" t) ("ArrowRight" t) ("ArrowRight" :false)
                     ("ArrowDown" t) ("ArrowUp" :false) ("ArrowDown" :false))))))

(ert-deftest romacs-game-input-live-edits ()
  (romacs-game-input-tests--with-game 'hoi4
    (romacs-game-input-tests--keys '("KeyF" t nil (control)))
    (cl-letf (((symbol-function 'read-string) (lambda (&rest _) "C-f"))
              ((symbol-function 'completing-read) (lambda (prompt options &rest _)
                                                          (should (string-search "C-f (currently right)" prompt))
                                                          (should (member "unbind" options))
                                                          "up")))
      (call-interactively #'romacs-game-input-set-key))
    (should (eq (cdr (assoc "C-f" (romacs-game-bindings 'hoi4))) 'right))
    (romacs-game-input-tests--keys '("KeyF" nil nil nil) '("KeyF" t nil (control)))
    (romacs-game-input-set-key "C-f" nil)
    (romacs-game-input-tests--keys '("KeyF" nil nil nil) '("KeyF" t nil (control)))
    (romacs-game-set-keys 'hoi4 '(("C-f" . down)))
    (romacs-game-input-apply-profile 'hoi4)
    (romacs-game-input-tests--keys '("KeyF" nil nil nil) '("KeyF" t nil (control)))
    (cl-letf (((symbol-function 'completing-read)
               (lambda (_prompt options &rest _) (car (member "Clear remaps" options)))))
      (call-interactively #'romacs-game-input-apply-profile))
    (romacs-game-input-tests--keys '("KeyF" nil nil nil) '("KeyF" t nil (control)))
    (should (equal (romacs-game-input-tests--edges)
                   '(("ArrowRight" t) ("ArrowRight" :false) ("ArrowUp" t)
                     ("ArrowUp" :false) ("ArrowDown" t) ("ArrowDown" :false))))))

(ert-deftest romacs-game-input-rejects-invalid-edits ()
  (with-temp-buffer
    (should-error (romacs-game-input-set-key "C-f" 'up) :type 'user-error))
  (romacs-game-input-tests--with-game 'hoi4
    (dolist (key '("C-c" "C-x" "C-g" "M-x" "a" 1))
      (should-error (romacs-game-input-set-key key 'down) :type 'user-error))
    (should-error (romacs-game-input-set-key "C-f" 'oops) :type 'user-error)
    (romacs-game-set-keys 'bad '(("C-c" . down)))
    (should-error (romacs-game-input-apply-profile 'bad) :type 'user-error)
    (romacs-game-input-tests--keys '("KeyF" t nil (control)))
    (should (equal (romacs-game-input-tests--edges) '(("ArrowRight" t))))))

(ert-deftest romacs-game-input-unmapped-and-reserved ()
  (romacs-game-input-tests--with-game nil
    (romacs-game-input-tests--keys
     '("ControlLeft" t nil (control)) '("KeyF" t nil (control))
     '("KeyC" t nil (control)) '("KeyX" t nil (control))
     '("KeyG" t nil (control)) '("ControlLeft" nil nil nil)
     '("AltLeft" t nil (meta)) '("KeyX" t nil (meta)) '("AltLeft" nil nil nil)
     '("KeyX" nil nil nil) '("KeyF" nil nil nil)
     '("KeyF" t nil nil) '("KeyF" nil nil (control))
     '("ShiftLeft" t nil (shift)) '("KeyA" t nil (shift))
     '("ShiftLeft" nil nil nil) '("KeyA" nil nil nil))
    (should (equal (romacs-game-input-tests--edges)
                   '(("KeyF" t) ("KeyF" :false) ("ShiftLeft" t) ("KeyA" t)
                     ("ShiftLeft" :false) ("KeyA" :false))))))

(ert-deftest romacs-game-input-command-sequences ()
  (romacs-game-input-tests--with-game 'hoi4
    (let ((map (make-sparse-keymap)))
      (set-keymap-parent map (romacs-game-input-map))
      (define-key map (kbd "C-c C-f") #'ignore)
      (use-local-map map))
    (dolist (key '("C-f" "C-n" "f" "<up>" "<S-up>" "<mouse-2>" "<down-mouse-3>"))
      (should (eq (key-binding (kbd key)) 'ignore)))
    (dolist (key '("<down-mouse-1>" "<S-down-mouse-1>" "<C-down-mouse-1>"))
      (should (eq (key-binding (kbd key)) 'romacs-surface-view-select-window)))
    (dolist (key '("C-x C-f" "C-g" "M-x"))
      (should (eq (key-binding (kbd key)) (global-key-binding (kbd key)))))
    ;; Deliver a physical edge between the prefix and command lookup.
    (dolist (prefix '(?\C-c ?\C-x))
      (let* ((unread-command-events (list prefix ?\C-f))
             (delivered nil)
             (romacs--key-read-functions
              (list (lambda (key)
                      (when (= key ?\C-f)
                        (setq delivered t)
                        (romacs-game-input-tests--keys '("KeyF" t nil (control))))))))
        (should (equal (read-key-sequence-vector nil) (vector prefix ?\C-f)))
        (should delivered)
        (romacs-game-input-tests--keys '("KeyF" nil nil nil))))
    (should-not romacs-game-input-tests--sent)
    (romacs-game-input-tests--keys '("KeyF" t nil (control)))
    (should (equal (romacs-game-input-tests--edges) '(("ArrowRight" t))))))

(ert-deftest romacs-game-input-edge-scroll-stops-on-leave-or-focus-loss ()
  (romacs-game-input-tests--with-game 'hoi4
    (funcall romacs-surface-pointer-function 42 'move 0.999 0.4 nil nil)
    (funcall romacs-surface-pointer-function 99 'leave nil nil nil nil)
    (should (= (length romacs-game-input-tests--sent) 1))
    (funcall romacs-surface-pointer-function 42 'leave nil nil nil nil)
    (should (equal (car romacs-game-input-tests--sent)
                   '((type . "motion") (u . 0.95) (v . 0.4))))
    (funcall romacs-surface-pointer-function 42 'move 0.0 0.999 nil nil)
    (romacs-game-input-tests--keys '(reset nil nil nil))
    (should (equal (car romacs-game-input-tests--sent)
                   '((type . "motion") (u . 0.05) (v . 0.95))))))

(ert-deftest romacs-game-input-surface-pointer ()
  (romacs-game-input-tests--with-game nil
    (dolist (event '((99 move 0.3 0.5 nil nil) (99 down 0.1 0.1 1 nil)
                     (42 move 0.0 0.5 nil nil) (42 down 0.1 0.2 5 nil)
                     (42 leave nil nil nil nil) (42 up nil nil 5 nil)
                     (42 wheel 0.3 0.4 (0.25 . -1.5) nil)
                     (42 reset nil nil focus-lost nil)))
      (apply romacs-surface-pointer-function event))
    (should (equal (reverse romacs-game-input-tests--sent)
                   '(((type . "motion") (u . 0.0) (v . 0.5))
                     ((type . "motion") (u . 0.1) (v . 0.2))
                     ((type . "button") (button . 5) (pressed . t))
                     ((type . "button") (button . 5) (pressed . :false))
                     ((type . "motion") (u . 0.3) (v . 0.4))
                     ((type . "wheel") (dx . 0.25) (dy . -1.5))
                     ((type . "reset")))))))

(ert-deftest romacs-game-input-focus-loss-and-teardown ()
  (romacs-game-input-tests--with-game 'hoi4
    (let ((before (copy-sequence window-state-change-functions)))
      (romacs-game-input-tests--keys
       '("KeyF" t nil (control)) '(reset nil nil nil)
       '("KeyF" nil nil nil) '("KeyF" t t nil) '("KeyF" t nil nil))
      (romacs-game-input-reset)
      (romacs-game-input-reset)
      (should-not romacs-key-edge-function)
      (should-not romacs-surface-pointer-function)
      (should (equal before window-state-change-functions))
      (should (equal (reverse romacs-game-input-tests--sent)
                     '(((type . "key") (code . "ArrowRight") (pressed . t))
                       ((type . "reset"))
                       ((type . "key") (code . "KeyF") (pressed . t))
                       ((type . "reset"))))))))

(ert-deftest romacs-game-input-selection-loss ()
  (romacs-game-input-tests--with-game 'hoi4
    (let ((game (current-buffer)) (window (selected-window)))
      (romacs--run-window-change-functions)
      (romacs-game-input-tests--keys '("KeyP" t nil (control)))
      (with-temp-buffer
        (let ((other (split-window)))
          (set-window-buffer other (current-buffer))
          (select-window other)
          (romacs--run-window-change-functions)
          (should (equal (car romacs-game-input-tests--sent) '((type . "reset"))))
          (select-window window)
          (romacs--run-window-change-functions)
          (with-current-buffer game
            (funcall romacs-surface-pointer-function 42 'down 0.2 0.5 1 nil))
          (set-window-buffer window (window-buffer other))
          (romacs--run-window-change-functions)
          (should (equal (car romacs-game-input-tests--sent) '((type . "reset"))))
          (should (= (length romacs-game-input-tests--sent) 5)))))))

(provide 'romacs-game-input-tests)
;;; romacs-game-input-tests.el ends here
