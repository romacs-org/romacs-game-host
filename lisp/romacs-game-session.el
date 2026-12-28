;;; romacs-game-session.el --- Play a game in a buffer  -*- lexical-binding: t; -*-

;;; Commentary:

;; `romacs-game-start' runs the host, `romacs-game-play', and shows its
;; pictures in a buffer.  The host owns the private display, the game's
;; processes and the frame socket.  Lisp binds the socket to a surface
;; and writes input as JSON lines.  `romacs-game-input' decides what a key
;; or the pointer sends, and when held input is let go.

;;; Code:

(require 'seq)
(require 'romacs-surface)
(require 'romacs-key-hint)
(require 'romacs-ui-card)

(defconst romacs-game-session--directory
  (file-name-directory (or load-file-name buffer-file-name
                           (locate-library "romacs-game-session"))))

(require 'romacs-game (expand-file-name "romacs-game.el" romacs-game-session--directory))
(require 'romacs-game-input
         (expand-file-name "romacs-game-input.el" romacs-game-session--directory))

(declare-function romacs-game-input-map "romacs-game-input" ())
(declare-function romacs-game-input-enable "romacs-game-input" (profile))
(declare-function romacs-game-input-reset "romacs-game-input" ())
(declare-function romacs-surface-connect-stream "crates/romacs-vm/src/prims/surface.rs" (path))
(declare-function romacs-surface-bind "crates/romacs-vm/src/prims/surface.rs" (stream producer))
(declare-function romacs-surface-detach-stream "crates/romacs-vm/src/prims/surface.rs" (stream))
(declare-function romacs-surface-destroy "crates/romacs-vm/src/prims/surface.rs" (id))

(defcustom romacs-game-play-program nil
  "The romacs-game-play program, or nil to search for it.
nil looks in this checkout's target/release, then on `exec-path'."
  :type '(choice (const :tag "Search" nil) file)
  :group 'romacs-game)

(defvar romacs-game-before-launch-hook nil
  "Run in a new game buffer after input setup, before starting its host.")

(defvar-local romacs-game-launch-wrapper nil
  "Optional program and arguments to prepend to the game inside its host.")

(defcustom romacs-game-resolution nil
  "Screen size for new games, as (WIDTH . HEIGHT) in pixels.
With nil, use the launch monitor's resolution up to 3840×2160,
falling back to 1280×720 if monitor geometry is unavailable.
Romacs scales the picture to fit the window."
  :type '(choice (const :tag "Use monitor resolution" nil)
                 (cons natnum natnum))
  :group 'romacs-game)

(defconst romacs-game-session--producer 1
  "The producer id the host paints as.")

(defconst romacs-game-session--log-limit 4000
  "How many characters of the host's latest stderr are kept.")

(defvar romacs-game-session--grace 30
  "Seconds a host may take to close its game before it gets SIGTERM.")

(defvar-local romacs-game--surface nil "The surface showing the game, or nil.")
(defvar-local romacs-game-session--stream nil "The frame stream, or nil.")
(defvar-local romacs-game-session--process nil "The host process.")
(defvar-local romacs-game-session--name nil "The game's name.")
(defvar-local romacs-game-session--identity nil "Steam App ID or local program and arguments.")
(defvar-local romacs-game-session--size nil "The surface's (WIDTH HEIGHT) in pixels.")
(defvar-local romacs-game-session--status 'starting "`starting', `running' or `ended'.")
(defvar-local romacs-game-session--failure nil "What went wrong, or nil.")

;;;; Values

(defun romacs-game-session--check (name profile args)
  "Signal a `user-error' unless NAME, PROFILE and ARGS can start a game."
  (unless (and (stringp name) (not (string-blank-p name)))
    (user-error "Expected a game name, got %S" name))
  (unless (symbolp profile)
    (user-error "Expected a key profile symbol or nil, got %S" profile))
  (unless (and (proper-list-p args) (seq-every-p #'stringp args)
               (member (car args) '("--appid" "--root" "--")))
    (user-error "Expected --appid, --root or -- arguments, got %S" args)))

(defun romacs-game-session--resolution ()
  "Choose the game screen size independently of the current window split."
  (or romacs-game-resolution
      (let* ((geometry (frame-monitor-attribute 'geometry))
             (width (nth 2 geometry))
             (height (nth 3 geometry)))
        (when (and (natnump width) (>= width 320)
                   (natnump height) (>= height 200))
          ;; Fit within the play host's bounds without stretching the image.
          (let ((w (min width 3840 (/ (* width 2160) height)))
                (h (min height 2160 (/ (* height 3840) width))))
            (when (and (>= w 320) (>= h 200)) (cons w h)))))
      '(1280 . 720)))

(defun romacs-game-session--command (program resolution args)
  "The command running PROGRAM at RESOLUTION, (WIDTH . HEIGHT), with ARGS.
The size comes first: what follows -- belongs to the game."
  `(,program "--width" ,(number-to-string (car resolution))
             "--height" ,(number-to-string (cdr resolution))
             ,@(mapcan (lambda (arg) (list "--wrapper-arg" arg)) romacs-game-launch-wrapper)
             ,@args))

(defun romacs-game-session--user-manager-p ()
  "Whether a systemd user manager can start scopes here."
  (when-let* ((runtime (getenv "XDG_RUNTIME_DIR")))
    (and (executable-find "systemd-run")
         (file-exists-p (expand-file-name "systemd/private" runtime)))))

(defun romacs-game-session--scoped (command identity unique)
  "Run COMMAND in a systemd scope of its own when IDENTITY is a Steam App ID.
The scope has the name Steam gives its games plus UNIQUE, a number, so
the desktop tells the game from Romacs.  systemd-run becomes the
command: its process, stdio and exit status stay the same."
  (if (integerp identity)
      `("systemd-run" "--user" "--scope" "--quiet" "--collect"
        ,(format "--unit=app-steam-app%d-%d.scope" identity unique)
        "--" ,@command)
    command))

(defun romacs-game-session--notice (name status failure log)
  "The buffer text for game NAME while it has no picture.
STATUS, FAILURE and LOG, the host's latest stderr, say why."
  (let* ((ended (eq status 'ended))
         (look (if failure 'error 'accent))
         (state (cond (failure "Failed") (ended "Ended") (t "Starting…")))
         (head (romacs-ui-card-head name :look look :state state
                                    :state-tone (if failure 'error 'muted)))
         (trace (and failure (not (string-blank-p log))
                     (propertize (string-trim-right log) 'face 'romacs-ui-card-note)))
         (footer (and ended (romacs-key-hints '((romacs-game-quit . "Close"))))))
    (concat "\n"
            (romacs-ui-card
             (string-join (delq nil (list failure trace
                                          (and footer (romacs-ui-rule :align-to '(- right 4)))
                                          footer)) "\n")
             :head head :look look :quiet t :inset 2))))

(defun romacs-game-session--exit-failure (process)
  "What the exit of PROCESS says went wrong, or nil."
  (let ((code (process-exit-status process)))
    (unless (and (eq (process-status process) 'exit) (zerop code))
      (format "romacs-game-play ended with %s %d" (process-status process) code))))

;;;; Host

(defun romacs-game-session--find-program ()
  "The host program to run."
  (let ((built (expand-file-name "../target/release/romacs-game-play"
                                 romacs-game-session--directory)))
    (cond (romacs-game-play-program
           (if (file-executable-p romacs-game-play-program)
               (expand-file-name romacs-game-play-program)
             (user-error "Cannot run %s, see `romacs-game-play-program'"
                         romacs-game-play-program)))
          ((file-executable-p built) built)
          ((executable-find "romacs-game-play"))
          (t (user-error "romacs-game-play not found: run `cargo build --release --features play' \
or set `romacs-game-play-program'")))))

(defun romacs-game-session--live-p ()
  "Whether the current buffer's game takes input."
  (and (not (eq romacs-game-session--status 'ended))
       (process-live-p romacs-game-session--process)))

(defun romacs-game-running-p ()
  "Whether the current buffer has a running game with a live picture."
  (and (eq major-mode 'romacs-game-mode)
       (eq romacs-game-session--status 'running)
       (romacs-game-session--live-p)))

(defun romacs-game--send (object)
  "Send OBJECT, an alist `json-serialize' takes, to the current buffer's game.
Without a running game, drop it."
  (when (romacs-game-session--live-p)
    (let ((line (concat (json-serialize object) "\n")))
      ;; The host can exit between the check and the write.
      (condition-case nil
          (process-send-string romacs-game-session--process line)
        (error nil)))))

(defun romacs-game-session--stop ()
  "Ask the host to quit and close its stdin.
The host closes the game and reaps it, so it is never killed outright.
One still running after `romacs-game-session--grace' gets SIGTERM."
  (let ((process romacs-game-session--process))
    (when (process-live-p process)
      (romacs-game--send '((type . "quit")))
      (ignore-errors (process-send-eof process))
      (run-at-time romacs-game-session--grace nil
                   (lambda ()
                     (when (process-live-p process)
                       (signal-process process 'SIGTERM)))))))

(defun romacs-game-session--log (process)
  "The latest stderr of the host PROCESS."
  (or (when-let* ((process) (pipe (process-get process 'romacs-game-log)))
        (process-get pipe 'romacs-game-text))
      ""))

(defun romacs-game-session--log-filter (pipe output)
  "Keep the end of the stderr OUTPUT from PIPE."
  (let ((text (concat (process-get pipe 'romacs-game-text) output)))
    (process-put pipe 'romacs-game-text
                 (substring text (- (min (length text) romacs-game-session--log-limit))))))

(defun romacs-game-session--spawn (command)
  "Run the host COMMAND for the current buffer, in the home directory."
  (let ((default-directory (expand-file-name "~/"))
        (pipe (make-pipe-process :name "romacs-game-log" :buffer nil :noquery t
                                 :coding 'utf-8-unix :sentinel #'ignore
                                 :filter #'romacs-game-session--log-filter)))
    (condition-case err
        ;; No :buffer, or killing the buffer would kill the host mid-cleanup.
        (let ((process (make-process :name "romacs-game-play" :buffer nil :command command
                                     :connection-type 'pipe :coding 'utf-8-unix :noquery t
                                     :stderr pipe
                                     :filter #'romacs-game-session--filter
                                     :sentinel #'romacs-game-session--sentinel)))
          (process-put process 'romacs-game-buffer (current-buffer))
          (process-put process 'romacs-game-log pipe)
          (setq romacs-game-session--process process))
      (error (delete-process pipe)
             (signal (car err) (cdr err))))))

;;;; Picture

(defun romacs-game-session--shown-size (buffer)
  "The smallest (WIDTH HEIGHT) of the graphic windows showing BUFFER, or nil.
They share one surface, which must fit each."
  (when-let* ((windows (seq-filter (lambda (window) (display-graphic-p (window-frame window)))
                                   (get-buffer-window-list buffer nil t))))
    (list (apply #'min (mapcar (lambda (window) (window-body-width window t)) windows))
          (apply #'min (mapcar (lambda (window) (window-body-height window t)) windows)))))

(defun romacs-game-session--content ()
  "The current buffer's text: the game's surface, or a notice without one."
  (if (and romacs-game--surface (eq romacs-game-session--status 'running))
      (propertize " " 'display (list 'surface :id romacs-game--surface
                                 :width (nth 0 romacs-game-session--size)
                                 :height (nth 1 romacs-game-session--size)
                                 :fit 'contain))
    (romacs-game-session--notice
     romacs-game-session--name romacs-game-session--status romacs-game-session--failure
     (romacs-game-session--log romacs-game-session--process))))

(defun romacs-game-session--draw ()
  "Show the current buffer's game or notice, and its header."
  (setq truncate-lines (and romacs-game--surface t))
  (let ((inhibit-read-only t))
    (erase-buffer)
    (insert (romacs-game-session--content))
    (goto-char (point-min)))
  (force-mode-line-update))

(defun romacs-game-session--fit ()
  "Size the current buffer's surface to its windows, if that changed."
  (when-let* ((romacs-game--surface)
              (size (romacs-game-session--shown-size (current-buffer)))
              ((not (equal size romacs-game-session--size))))
    (setq romacs-game-session--size size)
    (romacs-game-session--draw)))

(defun romacs-game-session--connect (socket width height)
  "Show the WIDTH by HEIGHT frames on SOCKET in the current buffer."
  (setq romacs-game-session--stream (romacs-surface-connect-stream socket)
        romacs-game--surface (or (romacs-surface-bind romacs-game-session--stream
                                                      romacs-game-session--producer)
                                 (error "No display to show the game on"))
        romacs-game-session--size (or (romacs-game-session--shown-size (current-buffer))
                                      (list width height)))
  (romacs-game-session--draw))

(defun romacs-game-session--detach (stream &optional delay)
  "Detach STREAM even after its buffer dies, backing off on a busy display."
  (condition-case err
      (romacs-surface-detach-stream stream)
    (error
     (if (>= (or delay 0) 2)
         (message "Cannot detach game stream %s: %s" stream (error-message-string err))
       (let ((next (if delay (* 2 delay) 0.05)))
         (run-at-time next nil #'romacs-game-session--detach stream next))))))

(defun romacs-game-session--disconnect ()
  "Free the current buffer's surface and stream."
  (let ((surface romacs-game--surface) (stream romacs-game-session--stream))
    (setq romacs-game--surface nil romacs-game-session--stream nil)
    (when surface (ignore-errors (romacs-surface-destroy surface)))
    (when stream (romacs-game-session--detach stream))))

;;;; Ending

(defun romacs-game-session--shutdown ()
  "Let go of input, ask the host to quit and free the surface, once."
  (unless (eq romacs-game-session--status 'ended)
    ;; Input goes first, while the host still hears it.
    (with-demoted-errors "Game input reset: %S" (romacs-game-input-reset))
    (romacs-game-session--stop)
    (setq romacs-game-session--status 'ended)
    (romacs-game-session--disconnect)))

(defvar romacs-game-session-ended-map
  (let ((map (make-sparse-keymap)))
    (define-key map (kbd "q") #'romacs-game-quit)
    (define-key map (kbd "C-c C-f") #'romacs-game-toggle-fullscreen)
    (define-key map (kbd "C-c C-q") #'romacs-game-quit)
    (set-keymap-parent map special-mode-map)
    map)
  "Keymap for reading the result after game input stops.")

(defun romacs-game-session--finish (failure)
  "End the current buffer's game and say so.
FAILURE is nil or what went wrong; the first one reported stays."
  (romacs-game-session--shutdown)
  (use-local-map romacs-game-session-ended-map)
  (setq header-line-format nil)
  (setq romacs-game-session--failure (or romacs-game-session--failure failure))
  (romacs-game-session--draw))

(defun romacs-game-session--teardown ()
  "Free what the current buffer holds as it is killed or changes mode.
The host may outlive the buffer to clean up; it no longer reports here."
  (romacs-game-session--shutdown)
  (setq romacs-game-session--process nil)
  (unless (remq (current-buffer) (romacs-game-session--buffers))
    (romacs-game-session--hook nil)))

;;;; Callbacks

(defun romacs-game-session--buffers ()
  "Every game buffer."
  (seq-filter (lambda (buffer) (eq (buffer-local-value 'major-mode buffer) 'romacs-game-mode))
              (buffer-list)))

(defun romacs-game-session--owner (process)
  "The buffer PROCESS still runs the game of, or nil."
  (let ((buffer (process-get process 'romacs-game-buffer)))
    (and (buffer-live-p buffer)
         (eq process (buffer-local-value 'romacs-game-session--process buffer))
         buffer)))

(defun romacs-game-session--receive (message)
  "Act on MESSAGE, an alist from the current buffer's host."
  (pcase (alist-get 'type message)
    ("ready"
     (when (and (eq romacs-game-session--status 'starting) (null romacs-game-session--stream))
       (condition-case err
           (romacs-game-session--connect (alist-get 'socket message)
                                         (alist-get 'width message)
                                         (alist-get 'height message))
         (error (romacs-game-session--finish
                 (concat "cannot show the picture: " (error-message-string err)))))))
    ("playing"
     (when (and romacs-game--surface (eq romacs-game-session--status 'starting))
       (setq romacs-game-input--host-cursor (eq t (alist-get 'cursor message))
             romacs-game-session--status 'running)
       (romacs-game-session--draw)))
    ("error"
     (setq romacs-game-session--failure
           (or romacs-game-session--failure (format "%s" (alist-get 'message message))))
     (romacs-game-session--draw))))

(defun romacs-game-session--filter (process output)
  "Act on each whole line of OUTPUT from the host PROCESS."
  (let ((lines (split-string (concat (process-get process 'romacs-game-pending) output) "\n")))
    (process-put process 'romacs-game-pending (car (last lines)))
    (dolist (line (butlast lines))
      (when-let* ((buffer (romacs-game-session--owner process))
                  (message (ignore-errors (json-parse-string line :object-type 'alist)))
                  ((consp message)))
        (with-current-buffer buffer
          (romacs-game-session--receive message))))))

(defun romacs-game-session--sentinel (process _event)
  "Report the end of the host PROCESS."
  (unless (process-live-p process)
    (let ((pipe (process-get process 'romacs-game-log)))
      ;; A process the host left behind can hold stderr open.
      (when (process-live-p pipe)
        (accept-process-output pipe 0)
        (delete-process pipe)))
    (when-let* ((buffer (romacs-game-session--owner process)))
      (with-current-buffer buffer
        (romacs-game-session--finish (romacs-game-session--exit-failure process))))))

(defun romacs-game-session--stream-ended (stream reason)
  "End the game whose frames came on STREAM, for REASON.
A host that exits closes its stream first, which is no failure."
  (when-let* ((buffer (seq-find (lambda (buffer)
                                  (eql stream (buffer-local-value 'romacs-game-session--stream
                                                                  buffer)))
                                (romacs-game-session--buffers))))
    (with-current-buffer buffer
      (romacs-game-session--finish (unless (eq reason 'closed) "the picture stream broke")))))

(defun romacs-game-session--windows-changed (&rest _)
  "Fit every game to the windows showing it."
  (dolist (buffer (romacs-game-session--buffers))
    (with-current-buffer buffer (romacs-game-session--fit))))

(defun romacs-game-session--hook (on)
  "Listen for window changes and stream ends if ON, else stop."
  (let ((change (if on #'add-hook #'remove-hook)))
    (dolist (hook '(window-buffer-change-functions window-size-change-functions))
      (funcall change hook #'romacs-game-session--windows-changed))
    (funcall change 'romacs-surface-stream-ended-functions #'romacs-game-session--stream-ended)))

;;;; Mode and commands

(defun romacs-game-session--header ()
  "The header line of a game buffer."
  (let* ((quit '((romacs-game-quit . "quit")))
         (actions (and (eq romacs-game-session--status 'running)
                       (append (when (romacs-game-input-mouse-look-p)
                                 (list (cons 'romacs-game-input-toggle-mouse
                                             (if (romacs-game-input--capturing-p)
                                                 "release mouse" "grab mouse"))))
                               '((romacs-game-input-set-key . "bind key")
                                 (romacs-game-toggle-fullscreen . "fullscreen")))))
         ;; Leave room for the buffer name and Game badge.
         (width (max 0 (- (window-width) (string-width (buffer-name)) 12)))
         (hints (romacs-key-hints (append actions quit))))
    (if (<= (string-width hints) width) hints
      (romacs-key-hints (append quit actions) nil width))))

(defvar romacs-game-mode-map
  (let ((map (make-sparse-keymap)))
    (define-key map (kbd "C-c C-k") #'romacs-game-input-set-key)
    (define-key map (kbd "C-c C-m") #'romacs-game-input-toggle-mouse)
    (define-key map (kbd "C-c C-q") #'romacs-game-quit)
    (define-key map (kbd "C-c C-f") #'romacs-game-toggle-fullscreen)
    (set-keymap-parent map (romacs-game-input-map))
    map)
  "Keymap of `romacs-game-mode'.")

(define-derived-mode romacs-game-mode romacs-surface-view-mode "Game"
  "Major mode of a buffer showing a game, made by `romacs-game-start'.
Killing the buffer or changing its mode quits the game.

\\{romacs-game-mode-map}"
  :interactive nil
  (setq-local header-line-format '(:eval (romacs-game-session--header)))
  (add-hook 'kill-buffer-hook #'romacs-game-session--teardown nil t)
  (add-hook 'change-major-mode-hook #'romacs-game-session--teardown nil t)
  (romacs-game-session--hook t))

(put 'romacs-game-mode 'no-clone t)
(put 'romacs-game-mode 'no-clone-indirect t)

(defun romacs-game-quit ()
  "Quit the game in the current buffer and kill the buffer."
  (interactive nil romacs-game-mode)
  (unless (eq major-mode 'romacs-game-mode) (user-error "Select a game buffer"))
  (kill-buffer (current-buffer)))

(defun romacs-game-toggle-fullscreen ()
  "Show the game alone, edge to edge, or put things back."
  (interactive nil romacs-game-mode)
  (unless (eq major-mode 'romacs-game-mode) (user-error "Select a game buffer"))
  (romacs-surface-view-toggle-fullscreen)
  (romacs-game-session--fit))

(defun romacs-game-session--identity (name args)
  "Steam games share a prefix per App ID, even after launch options change."
  (let ((target (if (equal (car args) "--root") (cddr args) args)))
    (if (and (equal (car target) "--appid") (cadr target)
             (string-match-p "\\`[0-9]+\\'" (cadr target)))
        (string-to-number (cadr target))
      (cons name args))))

(defun romacs-game-session--running (identity)
  "The live game buffer for IDENTITY, or nil."
  (seq-find (lambda (buffer)
              (with-current-buffer buffer
                (and (romacs-game-session--live-p)
                     (equal identity romacs-game-session--identity))))
            (romacs-game-session--buffers)))

(defun romacs-game-session--new-buffer (name)
  "A buffer for a new game NAME, reusing one whose game has ended."
  (let* ((title (format "*%s*" name))
         (old (get-buffer title)))
    (if (and old (with-current-buffer old
                   (and (eq major-mode 'romacs-game-mode)
                        (eq romacs-game-session--status 'ended))))
        old
      (generate-new-buffer title))))

(defun romacs-game-session--launch (name profile args program)
  "Run game NAME in the current buffer with PROFILE, ARGS and host PROGRAM."
  (romacs-game-mode)
  (setq romacs-game-session--name name
        romacs-game-session--identity (romacs-game-session--identity name args))
  (romacs-game-session--draw)
  (condition-case err
      (progn
        (romacs-game-input-enable profile)
        (run-hooks 'romacs-game-before-launch-hook)
        (let ((command (romacs-game-session--command
                        program (romacs-game-session--resolution) args)))
          (romacs-game-session--spawn
           (if (romacs-game-session--user-manager-p)
               (romacs-game-session--scoped command romacs-game-session--identity
                                            (floor (* 1000 (float-time))))
             command))))
    (error (romacs-game-session--finish (error-message-string err))
           (signal (car err) (cdr err)))))

;;;###autoload
(defun romacs-game-start (name profile args)
  "Play the game called NAME in a buffer and return the buffer.
PROFILE is a symbol in `romacs-game-key-profiles', or nil for none.
ARGS are romacs-game-play arguments, a list of strings starting with
--appid, --root or --.  Reuse an existing game with the same Steam App
ID, or the same NAME and ARGS for local programs."
  (romacs-game-session--check name profile args)
  (let ((running (romacs-game-session--running (romacs-game-session--identity name args))))
    (unless (or running (display-graphic-p))
      (user-error "Games need a graphical Romacs frame"))
    (let ((program (unless running (romacs-game-session--find-program)))
          (buffer (or running (romacs-game-session--new-buffer name))))
      (pop-to-buffer-same-window buffer)
      (unless running
        (with-current-buffer buffer
          (romacs-game-session--launch name profile args program)))
      buffer)))

(provide 'romacs-game-session)
;;; romacs-game-session.el ends here
