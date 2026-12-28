;;; romacs-game-session-tests.el --- Game buffer lifecycle  -*- lexical-binding: t; -*-

;; A shell script stands in for romacs-game-play.  The surface primitives
;; and the input module are stubbed, each call logged.

(require 'ert)
(require 'cl-lib)
(require 'seq)

(defconst romacs-game-session-tests--lisp
  (expand-file-name "../lisp/" (file-name-directory (or load-file-name buffer-file-name))))

(require 'romacs-game-session
         (expand-file-name "romacs-game-session.el" romacs-game-session-tests--lisp))

(defvar romacs-game-session-tests--log nil "Stubbed calls, newest first.")
(defvar romacs-game-session-tests--dir nil "The fake host's private directory.")

(defconst romacs-game-session-tests--ready
  "printf '{\"type\":\"rea'; sleep 0.05
printf 'dy\",\"socket\":\"/private/frames\",\"width\":1280,\"height\":720}\\n{\"type\":\"playing\"}\\n'\n")

(defconst romacs-game-session-tests--serve
  "while IFS= read -r line; do
  printf '%s\\n' \"$line\" >>\"$dir/input\"
  case $line in *quit*) sleep 0.1; echo cleaned >>\"$dir/input\"; exit 0;; esac
done
echo eof >>\"$dir/input\"\n")

(defun romacs-game-session-tests--record (tag value)
  "A stub logging (TAG ARGS...) and returning VALUE."
  (lambda (&rest args)
    (push (cons tag args) romacs-game-session-tests--log)
    value))

(defun romacs-game-session-tests--host (body)
  "Make the fake host run the shell code BODY; return its path."
  (let ((file (expand-file-name "host" romacs-game-session-tests--dir)))
    (write-region (format "#!/bin/sh\ndir=%s\nprintf '%%s\\n' \"$@\" >\"$dir/argv\"\n%s"
                          (shell-quote-argument romacs-game-session-tests--dir) body)
                  nil file nil 'silent)
    (set-file-modes file #o700)
    file))

(defun romacs-game-session-tests--lines (name)
  "The lines the fake host wrote to its file NAME."
  (let ((file (expand-file-name name romacs-game-session-tests--dir)))
    (when (file-exists-p file)
      (with-temp-buffer
        (insert-file-contents file)
        (split-string (buffer-string) "\n" t)))))

(defun romacs-game-session-tests--wait (predicate)
  "Fail unless PREDICATE holds within ten seconds."
  (let ((end (+ (float-time) 10)))
    (while (and (not (funcall predicate)) (< (float-time) end))
      (accept-process-output nil 0.02))
    (should (funcall predicate))))

(defun romacs-game-session-tests--wait-status (buffer status)
  (romacs-game-session-tests--wait
   (lambda () (eq (buffer-local-value 'romacs-game-session--status buffer) status))))

(defun romacs-game-session-tests--wait-exit (process)
  (romacs-game-session-tests--wait (lambda () (not (process-live-p process)))))

(defun romacs-game-session-tests--process (buffer)
  (buffer-local-value 'romacs-game-session--process buffer))

(defmacro romacs-game-session-tests--with-host (body &rest forms)
  "Run FORMS with a fake host of shell code BODY and logged stubs."
  (declare (indent 1))
  `(let* ((romacs-game-session-tests--dir (make-temp-file "romacs-game-session-" t))
          (romacs-game-session-tests--log nil)
          (romacs-game-play-program (romacs-game-session-tests--host ,body)))
     (cl-letf (((symbol-function 'display-graphic-p) (lambda (&rest _) t))
               ((symbol-function 'romacs-game-session--shown-size) (lambda (_) nil))
               ((symbol-function 'romacs-game-session--user-manager-p) #'ignore)
               ((symbol-function 'romacs-surface-connect-stream)
                (romacs-game-session-tests--record 'connect 5))
               ((symbol-function 'romacs-surface-bind) (romacs-game-session-tests--record 'bind 17))
               ((symbol-function 'romacs-surface-destroy)
                (romacs-game-session-tests--record 'destroy t))
               ((symbol-function 'romacs-surface-detach-stream)
                (romacs-game-session-tests--record 'detach t))
               ((symbol-function 'romacs-game-input-enable)
                (lambda (profile)
                  (push (list 'enable profile major-mode romacs-game-session--process)
                        romacs-game-session-tests--log)))
               ((symbol-function 'romacs-game-input-reset)
                (lambda ()
                  (push (list 'reset romacs-game--surface) romacs-game-session-tests--log)
                  (romacs-game--send '((type . "reset"))))))
       (unwind-protect (progn ,@forms)
         (let ((processes (mapcar #'romacs-game-session-tests--process
                                  (romacs-game-session--buffers))))
           (mapc #'kill-buffer (romacs-game-session--buffers))
           (dolist (process (delq nil processes))
             (when (process-live-p process) (delete-process process))))
         (delete-directory romacs-game-session-tests--dir t)))))

(defconst romacs-game-session-tests--good
  (concat romacs-game-session-tests--ready romacs-game-session-tests--serve))

(ert-deftest romacs-game-session-checks-arguments ()
  (should-not (romacs-game-session--check "HOI4" 'hoi4 '("--appid" "394360")))
  (should-not (romacs-game-session--check "Cube" nil '("--" "vkcube")))
  (dolist (bad '((nil nil ("--appid" "1")) (" " nil ("--appid" "1")) ("A" "hoi4" ("--appid" "1"))
                 ("A" nil nil) ("A" nil ("vkcube")) ("A" nil ("--appid" 1)) ("A" nil "--appid")))
    (should-error (apply #'romacs-game-session--check bad) :type 'user-error)))

(ert-deftest romacs-game-session-command-and-text ()
  (should (equal (romacs-game-session--command "/p" '(1280 . 720) '("--" "game" "--width"))
                 '("/p" "--width" "1280" "--height" "720" "--" "game" "--width")))
  (should (equal (romacs-game-session--scoped '("/p" "--" "game") 814380 7)
                 '("systemd-run" "--user" "--scope" "--quiet" "--collect"
                   "--unit=app-steam-app814380-7.scope" "--" "/p" "--" "game")))
  (should (equal (romacs-game-session--scoped '("/p") '("Cube" "--" "vkcube") 7) '("/p")))
  (let ((failed (romacs-game-session--notice "A" 'ended "bad" "trace"))
        (ended (romacs-game-session--notice "A" 'ended nil "noise")))
    (dolist (text '("A" "Failed" "bad" "trace"))
      (should (string-search text failed)))
    (should (string-search "Ended" ended))
    (should-not (string-search "noise" ended))
    (should (string-search "Starting" (romacs-game-session--notice "A" 'starting nil "")))))

(ert-deftest romacs-game-session-needs-a-display-and-a-program ()
  (romacs-game-session-tests--with-host romacs-game-session-tests--good
    (let ((romacs-game-play-program "/nonexistent/host"))
      (should-error (romacs-game-start "A" nil '("--appid" "1")) :type 'user-error))
    (cl-letf (((symbol-function 'display-graphic-p) #'ignore))
      (should-error (romacs-game-start "A" nil '("--appid" "1")) :type 'user-error))
    (should-not (romacs-game-session--buffers))
    (should-not (romacs-game-session-tests--lines "argv"))))

(ert-deftest romacs-game-session-plays-and-quits ()
  (romacs-game-session-tests--with-host romacs-game-session-tests--good
    (let* ((romacs-game-resolution '(1280 . 720))
           (buffer (romacs-game-start "HOI4" 'hoi4 '("--appid" "394360")))
           (process (romacs-game-session-tests--process buffer)))
      (should (eq buffer (window-buffer (selected-window))))
      (should (equal romacs-game-session-tests--log '((enable hoi4 romacs-game-mode nil))))
      (romacs-game-session-tests--wait-status buffer 'running)
      (should (equal (seq-take romacs-game-session-tests--log 2)
                     '((bind 5 1) (connect "/private/frames"))))
      (should (equal (romacs-game-session-tests--lines "argv")
                     '("--width" "1280" "--height" "720" "--appid" "394360")))
      (with-current-buffer buffer
        (should (eql romacs-game--surface 17))
        (should (equal (get-text-property (point-min) 'display)
                       '(surface :id 17 :width 1280 :height 720 :fit contain)))
        (cl-letf (((symbol-function 'window-width) (lambda (&rest _) 200)))
          (let ((header (romacs-game-session--header)))
            (dolist (text '("C-c C-k" "C-c C-q" "quit" "C-c C-f" "fullscreen"))
              (should (string-search text header)))))
        (cl-letf (((symbol-function 'window-width) (lambda (&rest _) 50)))
          (should (string-search "C-c C-q" (romacs-game-session--header))))
        (romacs-game--send '((type . "key") (code . "ArrowUp") (pressed . :false))))
      ;; The same game again is shown, not started.
      (should (eq buffer (romacs-game-start "HOI4" 'hoi4 '("--appid" "394360"))))
      (should (eq buffer (romacs-game-start "Map" 'hoi4
                                            '("--root" "/games" "--appid" "00394360"
                                              "--exe" "hoi4.exe" "--" "-debug"))))
      (should (eq process (romacs-game-session-tests--process buffer)))
      (setq romacs-game-session-tests--log nil)
      (with-current-buffer buffer (romacs-game-quit))
      (should-not (buffer-live-p buffer))
      (should (equal (reverse romacs-game-session-tests--log)
                     '((reset 17) (destroy 17) (detach 5))))
      (romacs-game-session-tests--wait-exit process)
      (should (equal (list (process-status process) (process-exit-status process)) '(exit 0)))
      (should (equal (romacs-game-session-tests--lines "input")
                     '("{\"type\":\"key\",\"code\":\"ArrowUp\",\"pressed\":false}"
                       "{\"type\":\"reset\"}" "{\"type\":\"quit\"}" "cleaned")))
      (should-not (memq #'romacs-game-session--stream-ended
                        romacs-surface-stream-ended-functions))
      (should-not (memq #'romacs-game-session--windows-changed window-size-change-functions)))))

(ert-deftest romacs-game-session-mode-change-quits ()
  (romacs-game-session-tests--with-host romacs-game-session-tests--good
    (let* ((buffer (romacs-game-start "A" nil '("--" "cube")))
           (process (romacs-game-session-tests--process buffer)))
      (romacs-game-session-tests--wait-status buffer 'running)
      (with-current-buffer buffer
        (fundamental-mode)
        (let ((inhibit-read-only t)) (erase-buffer) (insert "mine"))
        (romacs-game--send '((type . "reset"))))
      (romacs-game-session-tests--wait-exit process)
      (accept-process-output nil 0.05)
      (should (eql (process-exit-status process) 0))
      (should (equal (with-current-buffer buffer (buffer-string)) "mine"))
      (should (member '(detach 5) romacs-game-session-tests--log))
      (kill-buffer buffer))))

(ert-deftest romacs-game-session-starts-from-a-deleted-directory ()
  (romacs-game-session-tests--with-host romacs-game-session-tests--good
    (let ((buffer (let ((default-directory "/nonexistent/"))
                    (romacs-game-start "A" nil '("--appid" "1")))))
      (romacs-game-session-tests--wait-status buffer 'running))))

(ert-deftest romacs-game-session-restart-ignores-the-old-host ()
  (romacs-game-session-tests--with-host romacs-game-session-tests--good
    (let* ((buffer (romacs-game-start "A" nil '("--appid" "1")))
           (old (romacs-game-session-tests--process buffer)))
      (romacs-game-session-tests--wait-status buffer 'running)
      ;; Other arguments are another game, in its own buffer.
      (let ((other (romacs-game-start "A" nil '("--appid" "2"))))
        (should-not (eq other buffer))
        (kill-buffer other))
      ;; The display ends first; the old host is still cleaning up.
      (run-hook-with-args 'romacs-surface-stream-ended-functions 5 'closed)
      (should (eq (buffer-local-value 'romacs-game-session--status buffer) 'ended))
      (should-not (buffer-local-value 'romacs-game-session--failure buffer))
      (with-current-buffer buffer
        (should (eq (key-binding "q") #'romacs-game-quit))
        (should (eq (key-binding (kbd "C-c C-f")) #'romacs-game-toggle-fullscreen))
        (should (string-search "Close" (buffer-string))))
      (should (eq buffer (romacs-game-start "A" nil '("--appid" "1"))))
      (let ((new (romacs-game-session-tests--process buffer)))
        (should-not (eq old new))
        (romacs-game-session--filter old "{\"type\":\"error\",\"message\":\"stale\"}\n")
        (romacs-game-session-tests--wait-exit old)
        (romacs-game-session-tests--wait-status buffer 'running)
        (with-current-buffer buffer
          (should-not (eq (key-binding "q") #'romacs-game-quit)))
        (should-not (buffer-local-value 'romacs-game-session--failure buffer))
        (should (process-live-p new))
        (kill-buffer buffer)
        (romacs-game-session-tests--wait-exit new)))))

(ert-deftest romacs-game-session-reports-failures ()
  (dolist (case '(("echo '{\"type\":\"error\",\"message\":\"Steam is busy\"}'; exit 1"
                   "Steam is busy" "Steam is busy")
                  ("echo trace >&2; exit 3" "romacs-game-play ended with exit 3"
                   "trace")))
    (romacs-game-session-tests--with-host (car case)
      (let ((buffer (romacs-game-start "A" nil '("--appid" "1"))))
        (romacs-game-session-tests--wait-status buffer 'ended)
        (with-current-buffer buffer
          (should (equal romacs-game-session--failure (nth 1 case)))
          (dolist (text (cons "Failed" (cdr case)))
            (should (string-search text (buffer-string))))
          (should (eq (key-binding "q") #'romacs-game-quit))
          (should-not romacs-game--surface))))))

(ert-deftest romacs-game-session-frees-a-broken-picture ()
  (romacs-game-session-tests--with-host romacs-game-session-tests--good
    (cl-letf (((symbol-function 'romacs-surface-bind) #'ignore))
      (let* ((buffer (romacs-game-start "A" nil '("--appid" "1")))
             (process (romacs-game-session-tests--process buffer)))
        (romacs-game-session-tests--wait-status buffer 'ended)
        (should (member '(detach 5) romacs-game-session-tests--log))
        (romacs-game-session-tests--wait-exit process)
        (should (eql (process-exit-status process) 0))
        (should (string-search "No display" (buffer-local-value 'romacs-game-session--failure
                                                                buffer)))))))

(ert-deftest romacs-game-session-bad-profile-starts-nothing ()
  (romacs-game-session-tests--with-host romacs-game-session-tests--good
    (cl-letf (((symbol-function 'romacs-game-input-enable)
               (lambda (_) (user-error "No key profile"))))
      (should-error (romacs-game-start "A" 'none '("--appid" "1")) :type 'user-error)
      (with-current-buffer "*A*"
        (should-not romacs-game-session--process)
        (should (string-search "No key profile" (buffer-string))))
      (should-not (romacs-game-session-tests--lines "argv")))))

(ert-deftest romacs-game-session-terminates-a-stuck-host ()
  (romacs-game-session-tests--with-host
      (concat romacs-game-session-tests--ready
              "trap 'echo term >>\"$dir/input\"; exit 0' TERM\nwhile :; do sleep 0.02; done\n")
    (let* ((romacs-game-session--grace 0.2)
           (buffer (romacs-game-start "A" nil '("--appid" "1")))
           (process (romacs-game-session-tests--process buffer)))
      (romacs-game-session-tests--wait-status buffer 'running)
      (kill-buffer buffer)
      (should (process-live-p process))
      (romacs-game-session-tests--wait-exit process)
      (should (equal (romacs-game-session-tests--lines "input") '("term"))))))

(ert-deftest romacs-game-session-fits-its-smallest-window ()
  (let ((windows '((a 900 500) (b 600 700))))
    (cl-letf (((symbol-function 'get-buffer-window-list) (lambda (&rest _) (mapcar #'car windows)))
              ((symbol-function 'window-frame) #'identity)
              ((symbol-function 'display-graphic-p) (lambda (&rest _) t))
              ((symbol-function 'window-body-width) (lambda (w _) (nth 1 (assq w windows))))
              ((symbol-function 'window-body-height) (lambda (w _) (nth 2 (assq w windows)))))
      (should (equal (romacs-game-session--shown-size (current-buffer)) '(600 500)))
      (with-temp-buffer
        (setq romacs-game-session--status 'running romacs-game--surface 17 romacs-game-session--size '(1280 720))
        (romacs-game-session--fit)
        (should (equal (cl-subseq (get-text-property (point-min) 'display) 3 7)
                       '(:width 600 :height 500)))))))

(ert-deftest romacs-game-session-detach-retries-after-buffer-death ()
  (let (calls)
    (cl-letf (((symbol-function 'romacs-surface-detach-stream)
               (lambda (stream)
                 (push stream calls)
                 (when (null (cdr calls)) (error "Busy")))))
      (with-temp-buffer
        (setq romacs-game-session--stream 75)
        (romacs-game-session--disconnect))
      (romacs-game-session-tests--wait (lambda () (equal calls '(75 75)))))))

(ert-deftest romacs-game-session-preserves-name-collision ()
  (with-temp-buffer
    (rename-buffer "*Personal notes*")
    (insert "personal notes")
    (let ((other (romacs-game-session--new-buffer "Personal notes")))
      (should-not (eq (current-buffer) other))
      (kill-buffer other))
    (should (equal (buffer-string) "personal notes"))))

(ert-deftest romacs-game-session-exclusive-ownership ()
  (with-temp-buffer
    (insert "personal notes")
    (should-error (call-interactively #'romacs-game-quit) :type 'user-error)
    (should (equal (buffer-string) "personal notes")))
  (romacs-game-session-tests--with-host romacs-game-session-tests--good
    (with-current-buffer (romacs-game-start "A" nil '("--" "game"))
      (should-error (clone-buffer))
      (should-error (clone-indirect-buffer nil nil))
      (should (romacs-game-session--live-p))
      (romacs-game-quit))))

(ert-deftest romacs-game-session-keys ()
  (with-temp-buffer
    (use-local-map romacs-game-mode-map)
    (should (eq (key-binding (kbd "C-c C-k")) #'romacs-game-input-set-key))
    (should (eq (key-binding (kbd "C-c C-m")) #'romacs-game-input-toggle-mouse))
    (dolist (key '("C-c k" "C-c m"))
      (should-not (lookup-key romacs-game-mode-map (kbd key))))
    (should (eq (key-binding (kbd "C-c C-q")) #'romacs-game-quit))
    (should (eq (key-binding (kbd "C-c C-f")) #'romacs-game-toggle-fullscreen))
    (should (eq (key-binding [down-mouse-1]) #'romacs-surface-view-select-window))))

(ert-deftest romacs-game-session-monitor-launch ()
  (romacs-game-session-tests--with-host romacs-game-session-tests--good
    (cl-letf (((symbol-function 'frame-monitor-attribute)
               (lambda (attribute &rest _)
                 (when (eq attribute 'geometry) '(4000 0 2560 1440)))))
      (let ((buffer (romacs-game-start "Split" nil '("--" "demo"))))
        (romacs-game-session-tests--wait-status buffer 'running)
        (should (equal (romacs-game-session-tests--lines "argv")
                       '("--width" "2560" "--height" "1440" "--" "demo")))))))

(ert-deftest romacs-game-session-monitor-limits ()
  (let ((romacs-game-resolution nil))
    (dolist (case '(((0 0 1920 1080) 1920 . 1080)
                    ((-500 0 5120 2160) 3840 . 1620)
                    ((0 0 2880 5120) 1215 . 2160)
                    ((0 0 0 0) 1280 . 720)
                    (nil 1280 . 720)))
      (cl-letf (((symbol-function 'frame-monitor-attribute) (lambda (&rest _) (car case))))
        (should (equal (romacs-game-session--resolution) (cdr case)))))))

(ert-deftest romacs-game-session-game-wrapper ()
  (with-temp-buffer
    (let ((romacs-game-before-launch-hook
           (list (lambda () (setq-local romacs-game-launch-wrapper '("wrap" "--")))))
          (romacs-game-resolution '(1280 . 720))
          argv)
      (cl-letf (((symbol-function 'romacs-game-session--spawn)
                 (lambda (command) (setq argv command))))
        (romacs-game-session--launch "Fixture" 'hoi4 '("--" "demo") "/host")
        (should (equal argv '("/host" "--width" "1280" "--height" "720"
                              "--wrapper-arg" "wrap" "--wrapper-arg" "--" "--" "demo")))))))

(provide 'romacs-game-session-tests)
;;; romacs-game-session-tests.el ends here
