;;; romacs-game-input.el --- Physical input for a game buffer  -*- lexical-binding: t; -*-

(require 'romacs-surface)
(require 'romacs-game
         (expand-file-name "romacs-game.el"
                           (file-name-directory (or load-file-name buffer-file-name))))

(defvar romacs-game--surface)
(declare-function romacs-game--send "romacs-game-session" (object))
(declare-function romacs-surface-capture-pointer "crates/romacs-vm/src/prims/surface.rs" (id))
(declare-function romacs-surface-release-pointer "crates/romacs-vm/src/prims/surface.rs" ())
(defvar romacs--surface-capture)
(defvar romacs--surface-capture-owner)
(defvar-local romacs-game-input--capture nil
  "Capture request record acknowledged by the display, or nil.")

(defvar-local romacs-game-input--remaps nil
  "Physical rules from `romacs-game-key-remaps' for this buffer.")
(defvar-local romacs-game-input--held nil
  "Alist of physical keys and the targets chosen at press time.")
(defvar-local romacs-game-input--prefix nil
  "Non-nil while Romacs reads the rest of a command sequence.")
(defvar-local romacs-game-input--edge nil
  "Motion just inside the picture to stop edge scrolling on leave.")
(defvar-local romacs-game-input--watch nil
  "Window change function watching this buffer until the next reset.")

(defconst romacs-game-input--reserved '("KeyC" "KeyG" "KeyX"))

(defun romacs-game-input--rules (profile)
  (when profile
    (let ((rules (romacs-game-key-remaps profile)))
      (dolist (code romacs-game-input--reserved)
        (when (assoc (list 'control code) rules)
          (user-error "Romacs reserves C-c, C-g and C-x")))
      rules)))

(defun romacs-game-input--check-buffer ()
  (unless (eq romacs-key-edge-function #'romacs-game-input--key)
    (user-error "Select a running game buffer")))

(defun romacs-game-input-apply-profile (profile)
  "Use PROFILE in the current game buffer, or nil to clear remaps.
Held keys keep their targets until released.  Reapply after editing
`romacs-game-key-profiles'."
  (interactive
   (let ((profiles (mapcar (lambda (entry) (symbol-name (car entry)))
                           romacs-game-key-profiles)))
     (let ((choice (completing-read "Game profile: " (cons "Clear remaps" profiles) nil t)))
       (list (unless (equal choice "Clear remaps") (intern choice))))))
  (romacs-game-input--check-buffer)
  (setq romacs-game-input--remaps (romacs-game-input--rules profile)))

(defun romacs-game-input--rule (chord direction)
  "Validate CHORD even when unbinding and return its physical rule."
  (let ((romacs-game-key-profiles `((local (,chord . ,(or direction 'up))))))
    (seq-find (lambda (entry) (consp (car entry))) (romacs-game-input--rules 'local))))

(defun romacs-game-input--annotate (rules direction)
  "Show Control chords assigned to DIRECTION by RULES."
  (let* ((arrow (concat "Arrow" (capitalize direction)))
         (keys (seq-filter (lambda (rule) (equal (cdr rule) arrow)) rules)))
    (when keys
      (concat (make-string (- 9 (length direction)) ?\s)
              (mapconcat (lambda (rule) (concat "C-" (downcase (substring (cadar rule) 3))))
                         keys ", ")))))

(defun romacs-game-input-set-key (chord direction)
  "Bind CHORD, a string like \"C-f\", to DIRECTION in this game buffer.
DIRECTION is left, right, up, down or nil to unbind.  Changes affect
new presses only.  Use `romacs-game-set-keys' to edit a named profile."
  (interactive
   (let* ((key (read-string "Control chord (e.g. C-f): "))
          (physical (car (romacs-game-input--rule key nil)))
          (rules romacs-game-input--remaps)
          (current (cdr (assoc physical rules)))
          (default (if current (downcase (string-remove-prefix "Arrow" current)) "unbind"))
          (completion-extra-properties
           (list :display-sort-function #'identity
                 :annotation-function (lambda (name) (romacs-game-input--annotate rules name))))
          (choice (completing-read (format "Bind %s to: " key)
                                   '("up" "down" "left" "right" "unbind")
                                   nil t nil nil default)))
     (list key (unless (equal choice "unbind") (intern choice)))))
  (romacs-game-input--check-buffer)
  (let* ((rule (romacs-game-input--rule chord direction))
         (rest (seq-remove (lambda (entry) (equal (car rule) (car entry)))
                           romacs-game-input--remaps)))
    (setq romacs-game-input--remaps (if direction (cons rule rest) rest))))

(defun romacs-game-input--target (code modifiers rules)
  (cond
   ((member code '("ControlLeft" "ControlRight" "AltLeft" "AltRight"
                   "MetaLeft" "MetaRight" "SuperLeft" "SuperRight")) nil)
   ((equal modifiers '(control)) (cdr (assoc (list 'control code) rules)))
   ((or (null modifiers) (equal modifiers '(shift))) code)))

(defun romacs-game-input--step (held code pressed target)
  "Return (NEW-HELD . EDGE) for CODE, with EDGE nil for a shared target."
  (let ((entry (assoc code held)))
    (cond
     ((and pressed target (not entry))
      (cons (cons (cons code target) held) (unless (rassoc target held) target)))
     ((and (not pressed) entry)
      (let ((rest (remq entry held)))
        (cons rest (unless (rassoc (cdr entry) rest) (cdr entry)))))
     (t (cons held nil)))))

(defun romacs-game-input--leave ()
  (when romacs-game-input--edge
    (romacs-game--send romacs-game-input--edge)
    (setq romacs-game-input--edge nil)))

(defun romacs-game-input--mouse-owner ()
  "Return this buffer's pending or active request for the current surface."
  (and (eq (cdr romacs--surface-capture) (current-buffer))
       (eql (car romacs--surface-capture) romacs-game--surface)
       romacs--surface-capture))

(defun romacs-game-input--release ()
  (when (romacs-game-input--mouse-owner)
    (romacs-surface-release-pointer))
  (setq romacs-game-input--capture nil)
  (when romacs-game-input--watch
    (remove-hook 'window-state-change-functions romacs-game-input--watch)
    (setq romacs-game-input--watch nil))
  (setq romacs-game-input--held nil romacs-game-input--prefix nil)
  (romacs-game--send '((type . "reset")))
  (romacs-game-input--leave))

(defun romacs-game-input--watch-selection ()
  ;; A deleted window cannot run its old buffer's local hooks.
  (unless romacs-game-input--watch
    (let ((game (current-buffer)))
      (setq romacs-game-input--watch
            (lambda (_frame)
              (unless (eq game (window-buffer (selected-window)))
                (with-current-buffer game (romacs-game-input--release)))))
      (add-hook 'window-state-change-functions romacs-game-input--watch))))

(defun romacs-game-input--key (code pressed repeat modifiers)
  (cond
   ((eq code 'reset) (romacs-game-input--release))
   ((and (not repeat) (or (not pressed) (not romacs-game-input--prefix)))
    (let* ((target (and pressed (romacs-game-input--target
                                 code modifiers romacs-game-input--remaps)))
           (step (romacs-game-input--step romacs-game-input--held code pressed target)))
      (setq romacs-game-input--held (car step))
      (when (cdr step)
        (when pressed (romacs-game-input--watch-selection))
        (romacs-game--send `((type . "key") (code . ,(cdr step))
                             (pressed . ,(if pressed t :false)))))))))

(defun romacs-game-input-toggle-mouse ()
  "Toggle relative mouse input for this game.  C-g also releases the mouse."
  (interactive nil romacs-game-mode)
  (romacs-game-input--check-buffer)
  (unless (and romacs-game--surface (eq (window-buffer) (current-buffer)))
    (user-error "Select a game with a live picture"))
  (if (romacs-game-input--mouse-owner)
      (romacs-game-input--release)
    (romacs-game-input--leave)
    (unless (romacs-surface-capture-pointer romacs-game--surface)
      (user-error "Mouse capture needs a display"))
    (romacs-game-input--watch-selection)))

(defun romacs-game-input--captured (state)
  ;; Each request has its own cons, even when recapturing the same surface.
  (cond
   ((eq state 'active)
    (when (and romacs--surface-capture-owner
               (eq romacs--surface-capture-owner (romacs-game-input--mouse-owner)))
      (setq romacs-game-input--capture romacs--surface-capture-owner)
      (message "Mouse captured.  C-g releases it")))
   ((eq state 'released)
    (when (eq romacs--surface-capture-owner romacs-game-input--capture)
      (setq romacs-game-input--capture nil)))
   ((eq (car-safe state) 'failed)
    (message "Could not capture mouse: %s" (cadr state)))))

(defun romacs-game-input--pointer (surface kind u v data _modifiers)
  (when (and romacs-game--surface (eql surface romacs-game--surface))
    (when (and u v (not (romacs-game-input--mouse-owner)) (memq kind '(move down up wheel)))
      (setq romacs-game-input--edge
            (when (or (< u 0.05) (> u 0.95) (< v 0.05) (> v 0.95))
              (romacs-game-input--watch-selection)
              `((type . "motion") (u . ,(max 0.05 (min 0.95 u)))
                (v . ,(max 0.05 (min 0.95 v))))))
      (romacs-game--send `((type . "motion") (u . ,u) (v . ,v))))
    (pcase kind
      ('capture (romacs-game-input--captured data))
      ('relative
       (when (and romacs-game-input--capture
                  (eq romacs-game-input--capture (romacs-game-input--mouse-owner)))
         (romacs-game--send `((type . "relative") (dx . ,(car data)) (dy . ,(cdr data))))))
      ('leave (romacs-game-input--leave))
      ((or 'down 'up)
       (when (eq kind 'down) (romacs-game-input--watch-selection))
       (romacs-game--send `((type . "button") (button . ,data)
                            (pressed . ,(if (eq kind 'down) t :false)))))
      ('wheel (romacs-game--send `((type . "wheel") (dx . ,(car data)) (dy . ,(cdr data)))))
      ('reset
       (unless (and (romacs-game-input--mouse-owner)
                    (not (eq romacs--surface-capture-owner romacs--surface-capture)))
         (romacs-game-input--release))))))

(defun romacs-game-input-map ()
  "Return a parent keymap consuming ordinary events sent as game input."
  (let ((map (make-keymap)))
    (set-keymap-parent map romacs-surface-view-mode-map)
    (dolist (key (append (number-sequence ?\s ?~)
                         '(up down left right home end prior next insert delete
                           return kp-enter tab backtab backspace escape
                           f1 f2 f3 f4 f5 f6 f7 f8 f9 f10 f11 f12)))
      (define-key map (vector key) #'ignore)
      (define-key map (vector (event-convert-list (list 'shift key))) #'ignore))
    (dolist (key (number-sequence ?a ?z))
      (unless (member (format "Key%c" (upcase key)) romacs-game-input--reserved)
        (define-key map (vector (event-convert-list (list 'control key))) #'ignore)))
    (define-key map [127] #'ignore)
    (dolist (mods '(() (shift) (control) (control shift)))
      (dolist (key '(down-mouse-1 mouse-1 drag-mouse-1 down-mouse-2 mouse-2 drag-mouse-2
                     down-mouse-3 mouse-3 drag-mouse-3 down-mouse-4 mouse-4 drag-mouse-4
                     down-mouse-5 mouse-5 drag-mouse-5))
        (define-key map (vector (event-convert-list (append mods (list key))))
                    (if (eq key 'down-mouse-1) #'romacs-surface-view-select-window #'ignore))))
    map))

(defun romacs-game-input--sequence-start ()
  (setq romacs-game-input--prefix t))

(defun romacs-game-input--sequence-end ()
  (setq romacs-game-input--prefix nil))

(defun romacs-game-input-enable (profile)
  "Start forwarding input in this game buffer using PROFILE or nil."
  (setq romacs-game-input--remaps (romacs-game-input--rules profile))
  (setq-local romacs-key-edge-function #'romacs-game-input--key
              romacs-surface-pointer-function #'romacs-game-input--pointer)
  ;; Edges precede ordinary events.  C-c C-f must never press ArrowRight.
  (add-hook 'romacs--sequence-start-functions #'romacs-game-input--sequence-start nil t)
  (add-hook 'romacs--sequence-end-functions #'romacs-game-input--sequence-end nil t))

(defun romacs-game-input-reset ()
  "Release input and stop forwarding events from this game buffer."
  (when (eq romacs-key-edge-function #'romacs-game-input--key)
    (remove-hook 'romacs--sequence-start-functions #'romacs-game-input--sequence-start t)
    (remove-hook 'romacs--sequence-end-functions #'romacs-game-input--sequence-end t)
    (setq romacs-key-edge-function nil romacs-surface-pointer-function nil
          romacs-game-input--remaps nil)
    (romacs-game-input--release)))

(provide 'romacs-game-input)
;;; romacs-game-input.el ends here
