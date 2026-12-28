;;; romacs-game-input.el --- Physical input for a game buffer  -*- lexical-binding: t; -*-

(require 'romacs-surface)
(require 'romacs-game
         (expand-file-name "romacs-game.el"
                           (file-name-directory (or load-file-name buffer-file-name))))

(defvar romacs-game--surface)
(defvar romacs-game-session--status)
(declare-function romacs-game--send "romacs-game-session" (object))
(declare-function romacs-surface-capture-pointer "crates/romacs-vm/src/prims/surface.rs" (id))
(declare-function romacs-surface-release-pointer "crates/romacs-vm/src/prims/surface.rs" ())
(defvar romacs--surface-capture)
(defvar romacs--surface-capture-owner)
(defvar-local romacs-game-input--capture nil
  "Acknowledged capture until the display delivers its release event.")
(defvar-local romacs-game-input--host-cursor nil
  "Whether the current host can draw the game's cursor during capture.")
(defcustom romacs-game-mouse-look-profiles '(sekiro)
  "Profiles where the first left click captures the mouse for camera control.
Free pointer motion stays inside Romacs.  Use C-g to release capture."
  :type '(repeat symbol) :group 'romacs-game)

(defcustom romacs-game-camera-speed 720
  "Relative mouse units per second of keyboard camera movement."
  :type 'natnum :group 'romacs-game)

(defvar-local romacs-game-input--camera-timer nil
  "Timer while a camera direction is held in this buffer.")

(defvar-local romacs-game-input--profile nil
  "Current (NAME REGISTRY . RULES) or nil when remaps are cleared.")
(defvar-local romacs-game-input--edits nil
  "Buffer overrides by physical source.  A nil target disables a remap.")
(defvar-local romacs-game-input--held nil
  "Physical keys and buttons paired with their targets at press time.")
(defvar-local romacs-game-input--prefix nil
  "Non-nil while Romacs reads the rest of a command sequence.")
(defvar-local romacs-game-input--edge nil
  "Motion just inside the picture to stop edge scrolling on leave.")
(defvar-local romacs-game-input--watch nil
  "Window change function watching this buffer until the next reset.")

(defun romacs-game-input--load-profile (name)
  (cons name (cons romacs-game-key-profiles (romacs-game-key-remaps name))))

(defun romacs-game-input--rules ()
  "Refresh only when the setter or a dynamic binding replaces the registry."
  (when (and romacs-game-input--profile
             (not (eq (cadr romacs-game-input--profile) romacs-game-key-profiles)))
    (setq romacs-game-input--profile
          (romacs-game-input--load-profile (car romacs-game-input--profile))))
  (cddr romacs-game-input--profile))

(defun romacs-game-input--use-profile (profile)
  (setq romacs-game-input--profile (and profile (romacs-game-input--load-profile profile))
        romacs-game-input--edits nil))

(defun romacs-game-input--check-buffer ()
  (unless (eq romacs-key-edge-function #'romacs-game-input--key)
    (user-error "Select a running game buffer")))

(defun romacs-game-input-apply-profile (profile)
  "Use PROFILE in the current game buffer, or nil to clear remaps.
Discard local overrides.  Held inputs keep their targets until release.
Reapply after directly editing `romacs-game-key-profiles'."
  (interactive
   (let ((profiles (mapcar (lambda (entry) (symbol-name (car entry)))
                           romacs-game-key-profiles)))
     (let ((choice (completing-read "Game profile: " (cons "Clear remaps" profiles) nil t)))
       (list (unless (equal choice "Clear remaps") (intern choice))))))
  (romacs-game-input--check-buffer)
  (romacs-game-input--use-profile profile))

(defun romacs-game-input--source-label (source)
  (if (consp source)
      (concat "C-" (car (rassoc (cadr source) romacs-game--keys)))
    (car (rassoc source romacs-game--keys))))

(defun romacs-game-input--annotate (rules name)
  (let* ((target (cdr (assoc name romacs-game--keys)))
         (keys (and target (seq-filter (lambda (rule) (member target (ensure-list (cdr rule)))) rules))))
    (when keys
      (concat (make-string (max 1 (- 9 (length name))) ?\s)
              (mapconcat (lambda (rule) (romacs-game-input--source-label (car rule)))
                         keys ", ")))))

(defun romacs-game-input--read-binding ()
  (let* ((key (read-string "Game key (e.g. C-f or w): "))
         (source (romacs-game--source key))
         (edits romacs-game-input--edits)
         (rules (append edits (seq-remove (lambda (rule) (assoc (car rule) edits))
                                          (romacs-game-input--rules))))
         (current (cdr (assoc source rules)))
         (default (or (car (rassoc current romacs-game--keys)) "unbind"))
         (completion-extra-properties
          (list :display-sort-function #'identity
                :annotation-function (lambda (name) (romacs-game-input--annotate rules name))))
         (choice (completing-read (format "Bind %s to: " key)
                                  (cons "unbind" (mapcar #'car romacs-game--keys))
                                  nil t nil nil default)))
    (list key (unless (equal choice "unbind") choice))))

(defun romacs-game-input-set-key (key target)
  "Bind KEY to TARGET in this game buffer for new presses only.
Use a plain key or Control chord and a keyboard key, mouse-1 through
mouse-5, a look direction, a list of these to press together or nil
to unbind.  Reapply to undo edits."
  (interactive (romacs-game-input--read-binding))
  (romacs-game-input--check-buffer)
  (let ((source (romacs-game--source key))
        (output (and target (romacs-game--target target))))
    (setq romacs-game-input--edits
          (cons (cons source output)
                (seq-remove (lambda (rule) (equal source (car rule)))
                            romacs-game-input--edits)))))

(defun romacs-game-input--target (code modifiers edits rules)
  (unless (member code romacs-game--command-modifiers)
    ;; In camera profiles Shift is also a held game action (sprint).
    (let* ((sprint (and (equal modifiers '(shift control))
                        (seq-some (lambda (entry) (and (cdr entry) (symbolp (cdr entry))))
                                  (append edits rules))))
           (source (cond ((and sprint (member code '("ShiftLeft" "ShiftRight"))) code)
                         ((or sprint (equal modifiers '(control))) (list 'control code))
                         ((or (null modifiers) (equal modifiers '(shift))) code))))
      (when source
        (or (cdr (or (assoc source edits) (assoc source rules)))
            (and (stringp source) source))))))

(defun romacs-game-input--step (held code pressed targets)
  "Return (NEW-HELD . EDGES) for CODE pressing TARGETS together.
EDGES leave out targets another key holds."
  (let ((mine (seq-filter (lambda (entry) (equal (car entry) code)) held)))
    (cond
     ((and pressed targets (not mine))
      (cons (append (mapcar (lambda (target) (cons code target)) targets) held)
            (seq-remove (lambda (target) (rassoc target held)) targets)))
     ((and (not pressed) mine)
      (let ((rest (seq-remove (lambda (entry) (memq entry mine)) held)))
        (cons rest (seq-remove (lambda (target) (rassoc target rest))
                               (mapcar #'cdr mine)))))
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

(defun romacs-game-input--reset-held ()
  (romacs-game-input--stop-camera)
  (setq romacs-game-input--held nil romacs-game-input--prefix nil)
  (romacs-game--send '((type . "reset")))
  (romacs-game-input--leave))

(defun romacs-game-input--release ()
  (when (romacs-game-input--mouse-owner)
    (romacs-surface-release-pointer))
  (when romacs-game-input--watch
    (remove-hook 'window-state-change-functions romacs-game-input--watch)
    (setq romacs-game-input--watch nil))
  (romacs-game-input--reset-held))

(defun romacs-game-input--watch-selection ()
  ;; A deleted window cannot run its old buffer's local hooks.
  (unless romacs-game-input--watch
    (let ((game (current-buffer)))
      (setq romacs-game-input--watch
            (lambda (_frame)
              (unless (eq game (window-buffer (selected-window)))
                (with-current-buffer game (romacs-game-input--release)))))
      (add-hook 'window-state-change-functions romacs-game-input--watch))))

(defun romacs-game-input--stop-camera ()
  (when romacs-game-input--camera-timer
    (cancel-timer romacs-game-input--camera-timer)
    (setq romacs-game-input--camera-timer nil)))

(defun romacs-game-input--camera-motion (held speed)
  "Compute one 60 Hz delta for HELD, counting each direction once."
  (let* ((x (- (if (rassq 'look-right held) 1 0) (if (rassq 'look-left held) 1 0)))
         (y (- (if (rassq 'look-down held) 1 0) (if (rassq 'look-up held) 1 0)))
         (step (/ speed (if (= 0 (* x y)) 60.0 (* 60 (sqrt 2.0))))))
    (unless (and (zerop x) (zerop y))
      (cons (* x step) (* y step)))))

(defun romacs-game-input--pan ()
  (when-let* ((delta (romacs-game-input--camera-motion
                      romacs-game-input--held romacs-game-camera-speed)))
    (romacs-game-input-relative (car delta) (cdr delta))))

(defun romacs-game-input--camera (pressed)
  "Start on the first press, stop when the last direction is released."
  (cond
   ((not (seq-some (lambda (entry) (symbolp (cdr entry))) romacs-game-input--held))
    (romacs-game-input--stop-camera))
   ((and pressed (not romacs-game-input--camera-timer))
    (let ((game (current-buffer)) timer)
      (romacs-game-input--pan)
      (setq timer
            (run-at-time
             (/ 1.0 60) (/ 1.0 60)
             (lambda ()
               (when (buffer-live-p game)
                 (with-current-buffer game
                   (when (eq timer romacs-game-input--camera-timer)
                     (if (eq game (window-buffer (selected-window)))
                         (romacs-game-input--pan)
                       (romacs-game-input--release)))))))
            romacs-game-input--camera-timer timer)))))

(defun romacs-game-input--switch (source pressed target)
  "Press or release SOURCE, which holds TARGET, one target or a list."
  (let ((step (romacs-game-input--step romacs-game-input--held source pressed
                                       (ensure-list target))))
    (setq romacs-game-input--held (car step))
    (dolist (edge (cdr step))
      (when pressed (romacs-game-input--watch-selection))
      (if (symbolp edge)
          (romacs-game-input--camera pressed)
        (romacs-game--send
         (append (if (integerp edge)
                     `((type . "button") (button . ,edge))
                   `((type . "key") (code . ,edge)))
                 `((pressed . ,(if pressed t :false)))))))))

(defun romacs-game-input-profile ()
  "Return the name of the current game's key profile, or nil."
  (car romacs-game-input--profile))

(defun romacs-game-input-mouse-look-p ()
  "Whether the current profile uses click-to-capture mouse look."
  (memq (romacs-game-input-profile) romacs-game-mouse-look-profiles))

(defun romacs-game-input-target (target)
  "Validate TARGET for an external switch and return its host code or codes."
  (romacs-game--target target))

(defun romacs-game-input-switch (source pressed &optional target)
  "Forward an external switch using the same holds as keys and clicks.
SOURCE is a device-specific list, such as (pad a).  On press, TARGET
is a key name, arrow, mouse button or list as in `romacs-game-set-keys'.
Release only needs SOURCE.  Ignore late releases after a session ends."
  (unless (consp source) (user-error "Expected a device and switch"))
  (when pressed (romacs-game-input--check-buffer))
  (when (eq romacs-key-edge-function #'romacs-game-input--key)
    (romacs-game-input--switch source pressed (and pressed (romacs-game-input-target target)))))

(defun romacs-game-input-relative (dx dy)
  "Move the current game's pointer by DX and DY pixels."
  (romacs-game-input--check-buffer)
  (unless (and (numberp dx) (numberp dy)) (user-error "Expected pointer deltas"))
  (romacs-game--send `((type . "relative") (dx . ,dx) (dy . ,dy))))

(defun romacs-game-input--key (code pressed repeat modifiers)
  (cond
   ((eq code 'reset) (romacs-game-input--release))
   ((and (not repeat) (or (not pressed) (not romacs-game-input--prefix)))
    (romacs-game-input--switch
     code pressed (and pressed (romacs-game-input--target
                                code modifiers romacs-game-input--edits
                                (romacs-game-input--rules)))))))

(defun romacs-game-input-toggle-mouse ()
  "Toggle relative mouse input for this game.  C-g also releases the mouse."
  (interactive nil romacs-game-mode)
  (romacs-game-input--check-buffer)
  (unless (and romacs-game--surface (eq romacs-game-session--status 'running)
               (eq (window-buffer) (current-buffer)))
    (user-error "Select a game with a live picture"))
  (if (romacs-game-input--mouse-owner)
      (romacs-game-input--release)
    (unless (romacs-surface-capture-pointer romacs-game--surface)
      (user-error "Mouse capture needs a display"))
    (romacs-game-input--watch-selection)))

(defun romacs-game-input--captured (state)
  ;; Each request has its own cons, even when recapturing the same surface.
  (cond
   ((eq state 'active)
    (setq romacs-game-input--capture romacs--surface-capture-owner)
    (when (romacs-game-input--capturing-p)
      (romacs-game-input--leave)
      (when romacs-game-input--host-cursor
        (romacs-game--send '((type . "cursor") (visible . t))))
      (message "Mouse captured.  C-g releases it")))
   ((eq state 'released)
    (when (eq romacs--surface-capture-owner romacs-game-input--capture)
      (when (and romacs-game-input--capture romacs-game-input--host-cursor)
        (romacs-game--send '((type . "cursor") (visible . :false))))
      (setq romacs-game-input--capture nil)))
   ((eq (car-safe state) 'failed)
    (message "Could not capture mouse: %s" (cadr state)))))

(defun romacs-game-input--capturing-p ()
  (and romacs-game-input--capture
       (eq romacs-game-input--capture (romacs-game-input--mouse-owner))))

(defun romacs-game-input--pointer-reset (reason)
  (cond
   ;; A new grab ends absolute button presses, including shared targets.
   ((and (null romacs--surface-capture-owner) (eq reason 'released))
    (dolist (entry romacs-game-input--held)
      (when (integerp (car entry))
        (romacs-game-input--switch (car entry) nil nil))))
   ((null romacs--surface-capture-owner) (romacs-game-input--reset-held))
   ;; Ignore late resets from a grab we already released.
   ((eq romacs--surface-capture-owner (romacs-game-input--mouse-owner))
    (romacs-game-input--release))))

(defun romacs-game-input--pointer (surface kind u v data _modifiers)
  (when (and romacs-game--surface (eql surface romacs-game--surface))
    (when (and u v (not romacs-game-input--capture) (not (romacs-game-input-mouse-look-p))
               (memq kind '(move down up wheel)))
      (setq romacs-game-input--edge
            (when (or (< u 0.05) (> u 0.95) (< v 0.05) (> v 0.95))
              (romacs-game-input--watch-selection)
              `((type . "motion") (u . ,(max 0.05 (min 0.95 u)))
                (v . ,(max 0.05 (min 0.95 v))))))
      (romacs-game--send `((type . "motion") (u . ,u) (v . ,v))))
    (pcase kind
      ('capture (romacs-game-input--captured data))
      ('relative
       (when (romacs-game-input--capturing-p)
         (romacs-game-input-relative (car data) (cdr data))))
      ('leave (romacs-game-input--leave))
      ('down
       (cond
        ((romacs-game-input--capturing-p) (romacs-game-input--switch data t data))
        ((and u v (not (romacs-game-input-mouse-look-p)))
         (romacs-game-input--switch data t data))
        ((and u v (eql data 1) (not (romacs-game-input--mouse-owner))
              (eq romacs-game-session--status 'running) (eq (window-buffer) (current-buffer)))
         (romacs-game-input-toggle-mouse))))
      ('up (romacs-game-input--switch data nil nil))
      ('wheel
       (when (or (romacs-game-input--capturing-p)
                 (not (or romacs-game-input--capture (romacs-game-input-mouse-look-p))))
         (romacs-game--send `((type . "wheel") (dx . ,(car data)) (dy . ,(cdr data))))))
      ('reset (romacs-game-input--pointer-reset data)))))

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
    (dolist (key romacs-game--chords)
      (unless (member (romacs-game--key (char-to-string key)) romacs-game--reserved)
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
  (romacs-game-input--use-profile profile)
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
          romacs-game-input--profile nil romacs-game-input--edits nil romacs-game-input--capture nil)
    (romacs-game-input--release)))

(provide 'romacs-game-input)
;;; romacs-game-input.el ends here
