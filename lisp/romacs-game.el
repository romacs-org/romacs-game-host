;;; romacs-game.el --- Personal game controls  -*- lexical-binding: t; -*-

(require 'seq)
(require 'isolate)

(defgroup romacs-game nil
  "Application-specific key bindings for games."
  :group 'applications)

(defcustom romacs-game-key-profiles
  '((hoi4 ("C-f" . right) ("C-b" . left) ("C-n" . down) ("C-p" . up))
    (doom ("C-f" . right) ("C-b" . left) ("C-n" . down) ("C-p" . up))
    (sekiro ("C-f" . "d") ("C-b" . "a") ("C-n" . "s") ("C-p" . "w")
            ("C-j" . "SPC") ("C-a" . mouse-1) ("C-d" . mouse-3)))
  "Alist of game names and their bindings.
Each source is a plain key or a C-letter string except C-c, C-g and C-x.
Targets are keyboard strings (letters, digits, SPC, RET, ESC, named
keys or physical codes), arrow symbols or mouse-1 through mouse-5.
Use `romacs-game-set-keys' to update running game buffers as well."
  :type '(alist :key-type symbol
                :value-type (alist :key-type string :value-type (choice string symbol))))

(defvar-local romacs-game--profile nil
  "Active (NAME . PHYSICAL-RULES) for this game buffer, or nil.")

(defconst romacs-game--reserved '("KeyC" "KeyG" "KeyX"))
(defconst romacs-game--command-modifiers
  '("ControlLeft" "ControlRight" "AltLeft" "AltRight"
    "MetaLeft" "MetaRight" "SuperLeft" "SuperRight"))

(defconst romacs-game--keys
  (append
   '(("up" . "ArrowUp") ("down" . "ArrowDown") ("left" . "ArrowLeft")
     ("right" . "ArrowRight") ("SPC" . "Space") ("RET" . "Enter")
     ("ESC" . "Escape") ("TAB" . "Tab") ("DEL" . "Backspace")
     ("mouse-1" . 1) ("mouse-2" . 2) ("mouse-3" . 3) ("mouse-4" . 4) ("mouse-5" . 5))
   (mapcar (lambda (c) (cons (char-to-string c) (format "Key%c" (upcase c))))
           (number-sequence ?a ?z))
   (mapcar (lambda (n) (cons (number-to-string n) (format "Digit%d" n)))
           (number-sequence 0 9))
   (mapcar (lambda (code) (cons code code))
           '("Home" "End" "PageUp" "PageDown" "Insert" "Delete" "Pause"
             "F1" "F2" "F3" "F4" "F5" "F6" "F7" "F8" "F9" "F10" "F11" "F12"
             "ShiftLeft" "ShiftRight" "ControlLeft" "ControlRight"
             "AltLeft" "AltRight" "SuperLeft" "SuperRight"))
   '(("-" . "Minus") ("=" . "Equal") ("[" . "BracketLeft") ("]" . "BracketRight")
     (";" . "Semicolon") ("'" . "Quote") ("`" . "Backquote") ("\\" . "Backslash")
     ("," . "Comma") ("." . "Period") ("/" . "Slash")))
  "Picker labels and host targets, physical codes or button numbers.")

(defun romacs-game--key (name)
  "Resolve a picker label, physical code or legacy symbol to a host target."
  (let ((label (cond ((stringp name) name)
                     ((memq name '(left right up down mouse-1 mouse-2 mouse-3 mouse-4 mouse-5))
                      (symbol-name name))
                     (t (user-error "Invalid game key %S" name)))))
    (or (cdr (assoc-string label romacs-game--keys t))
        (cdr (rassoc label romacs-game--keys))
        (cdr (assoc-string label '(("return" . "Enter") ("enter" . "Enter")
                                   ("escape" . "Escape") ("backspace" . "Backspace")
                                   ("space" . "Space") (" " . "Space")) t))
        (user-error "Unknown game key %S" name))))

(defun romacs-game--source (key)
  (unless (stringp key) (user-error "Expected a game key string, got %S" key))
  (let ((case-fold-search nil))
    (if (string-match-p "\\`C-[a-z]\\'" key)
        (let ((code (romacs-game--key (substring key 2))))
          (when (member code romacs-game--reserved)
            (user-error "Romacs reserves C-c, C-g and C-x"))
          (list 'control code))
      (let ((code (romacs-game--key key)))
        (when (or (integerp code) (member code romacs-game--command-modifiers))
          (user-error "Expected a plain key or C-letter, got %s" key))
        code))))

(defun romacs-game--compile (bindings)
  (unless (and bindings (proper-list-p bindings))
    (user-error "A game needs a list of key bindings"))
  (let ((seen (make-hash-table :test #'equal)) rules)
    (dolist (entry bindings)
      (unless (consp entry) (user-error "Expected a key binding, got %S" entry))
      (let ((source (romacs-game--source (car entry))))
        (when (gethash source seen) (user-error "Duplicate game key %s" (car entry)))
        (puthash source t seen)
        (push (cons source (romacs-game--key (cdr entry))) rules)))
    (append '(("ControlLeft") ("ControlRight")) (nreverse rules))))

(defun romacs-game--bindings (game)
  (let ((profile (assq game romacs-game-key-profiles)))
    (unless profile (user-error "No key profile for %s" game))
    (cdr profile)))

(defun romacs-game-bindings (game)
  "Return the validated key bindings for GAME, a profile symbol."
  (let ((bindings (romacs-game--bindings game)))
    (romacs-game--compile bindings)
    bindings))

(defun romacs-game--copy-binding (entry)
  (cons (copy-sequence (car entry))
        (if (stringp (cdr entry)) (copy-sequence (cdr entry)) (cdr entry))))

(defun romacs-game-set-keys (game bindings)
  "Replace GAME's BINDINGS for new starts and buffers following GAME.
Held inputs keep their original targets.  Buffer-local edits take
precedence until the profile is reapplied.  For persistent changes
put this call in your init or customize `romacs-game-key-profiles'."
  (unless (and game (symbolp game)) (user-error "Expected a game symbol"))
  (let ((profile (cons game (romacs-game--compile bindings))))
    (setq romacs-game-key-profiles
          (cons (cons game (mapcar #'romacs-game--copy-binding bindings))
                (seq-remove (lambda (entry) (eq (car entry) game)) romacs-game-key-profiles)))
    (dolist (buffer (buffer-list))
      (when (eq game (car (buffer-local-value 'romacs-game--profile buffer)))
        (with-current-buffer buffer (setq romacs-game--profile profile))))
    romacs-game-key-profiles))

(defun romacs-game-key-remaps (game)
  "Translate GAME to physical remaps for Romacs surface clients.
Reserve both Control keys for chords.  Targets are physical code
strings or button numbers.  Clients own held inputs and reset."
  (romacs-game--compile (romacs-game--bindings game)))

(defvar romacs-doom-key-remaps)

(defun romacs-game--doom-owned-p (entry)
  (or (member (car entry) '("ControlLeft" "ControlRight"))
      (and (consp (car entry)) (eq (caar entry) 'control)
           (equal (length (car entry)) 2)
           (member (cdr entry) '("ArrowUp" "ArrowDown" "ArrowLeft" "ArrowRight")))))

;;;###autoload
(defun romacs-game-apply-doom-keys ()
  "Use the Doom profile in this Doom buffer, including from its mode hook.
This reserves Control for chords.  Use F or the mouse to fire."
  (interactive)
  (unless (derived-mode-p 'romacs-doom-mode) (user-error "Select a Doom buffer"))
  (let ((rules (romacs-game-key-remaps 'doom)))
    (unless (seq-every-p #'romacs-game--doom-owned-p rules)
      (user-error "Doom needs Control chords mapped to arrows"))
    (setq-local romacs-doom-key-remaps
                (append rules (seq-remove #'romacs-game--doom-owned-p romacs-doom-key-remaps)))))

(defconst romacs-game--directory
  (file-name-directory (or load-file-name buffer-file-name (locate-library "romacs-game"))))
(declare-function romacs-game-hoi4-export "romacs-game-hoi4" (game-dir destination bindings))

;;;###autoload
(defun romacs-game-export-hoi4 (game-dir destination)
  "Build a local control mod from GAME-DIR in a new directory DESTINATION.
Return the worker future.
Select the folder containing hoi4.exe.  This does not install or activate it."
  (interactive (list (read-directory-name "Hearts of Iron IV folder: " nil nil t)
                     (read-file-name "New directory for the mod: " nil nil nil "romacs-hoi4")))
  (let ((job (isolate-spawn
              '(lambda (reader dir output keys)
                 (require 'romacs-game-hoi4 reader)
                 (romacs-game-hoi4-export dir output keys))
              (expand-file-name "romacs-game-hoi4.el" romacs-game--directory)
              (expand-file-name game-dir) (expand-file-name destination)
              (romacs-game-bindings 'hoi4))))
    (isolate-on-done
     job (lambda (done)
           (condition-case err
               (message "Exported HOI4 controls to %s" (isolate-await done))
             (error (message "HOI4 export failed: %s" (error-message-string err))))))
    job))

(provide 'romacs-game)
;;; romacs-game.el ends here
