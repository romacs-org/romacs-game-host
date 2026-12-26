;;; romacs-steam-tests.el --- Isolated Steam library tests  -*- lexical-binding: t; -*-

(require 'ert)
(require 'romacs-steam)

(defun romacs-steam-tests--program (file body)
  (with-temp-file file (insert "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$0.args\"\n" body "\n"))
  (set-file-modes file #o700))

(defun romacs-steam-tests--args (file)
  (with-temp-buffer
    (insert-file-contents (concat file ".args"))
    (split-string (buffer-string) "\n" t)))

(defun romacs-steam-tests--reply (text)
  (with-temp-file (concat romacs-steam-host-program ".json") (insert text)))

(defconst romacs-steam-tests--installed
  "{\"appid\":394360,\"name\":\"Hearts of Iron IV\",\"installed\":true,\"last_played\":1700000000,\"cover\":null}")

(defconst romacs-steam-tests--cached
  "{\"appid\":12,\"name\":\"Παιχνίδι\",\"installed\":false,\"last_played\":0,\"cover\":null}")

(defmacro romacs-steam-tests--with-host (&rest body)
  (declare (indent 0))
  `(let* ((views '(romacs-steam-mode romacs-steam-detail-mode))
          (existing (buffer-list))
          (process-environment (cons "XDG_RUNTIME_DIR" process-environment))
          (dir (make-temp-file "steam fixture " t))
          (romacs-steam-host-program (expand-file-name "host" dir))
          (romacs-steam-program (expand-file-name "fake steam" dir))
          (romacs-steam-root (expand-file-name "library ; &" dir)))
     (unwind-protect
         (save-window-excursion
           (skip-when (seq-some (lambda (buffer) (memq (buffer-local-value 'major-mode buffer) views))
                                existing))
           (romacs-steam-tests--program romacs-steam-host-program "cat \"$0.json\"")
           (romacs-steam-tests--program romacs-steam-program "exit 0")
           (romacs-steam-tests--reply
            (concat "{\"games\":[" romacs-steam-tests--installed "," romacs-steam-tests--cached "],\"warnings\":[]}"))
           ,@body)
       (dolist (buffer (seq-difference (buffer-list) existing))
         (when (memq (buffer-local-value 'major-mode buffer) views)
           (kill-buffer buffer)))
       (delete-directory dir t))))

(defun romacs-steam-tests--key (key)
  (call-interactively (key-binding (kbd key))))

(defun romacs-steam-tests--wait (process)
  (let ((limit (+ (float-time) 4)))
    (while (and (process-live-p process) (< (float-time) limit))
      (accept-process-output process 0.05))
    (should-not (process-live-p process))))

(defun romacs-steam-tests--scan ()
  (romacs-steam)
  (romacs-steam-tests--wait romacs-steam--request)
  (should-not romacs-steam--request))

(defun romacs-steam-tests--open ()
  "Check detached delivery but wait for the fixture to write its arguments."
  (let ((run (symbol-function 'call-process)) detached)
    (cl-letf (((symbol-function 'call-process)
               (lambda (program input output display &rest args)
                 (setq detached (and (equal program romacs-steam-program) (eql output 0)))
                 (apply run program input nil display args))))
      (romacs-steam-tests--key "o"))
    (should detached)))

(ert-deftest romacs-steam-browse-then-explicit-action ()
  (romacs-steam-tests--with-host
    (romacs-steam-tests--scan)
    (should (equal (romacs-steam-tests--args romacs-steam-host-program)
                   (list "library" "--root" romacs-steam-root)))
    (should buffer-read-only)
    (should (= (plist-get (romacs-list-row) :id) 394360))
    (romacs-steam-tests--key "RET")
    (should (string-match-p "Installed +App ID 394360" (buffer-string)))
    (should (string-match-p "Last played 2023-" (buffer-string)))
    (should (string-match-p "o Play via Steam" (buffer-string)))
    (should-not (file-exists-p (concat romacs-steam-program ".args")))
    (romacs-steam-tests--open)
    (romacs-steam-tests--key "b")
    (romacs-steam-tests--key "n")
    (romacs-steam-tests--key "RET")
    (should (string-match-p "Cached +App ID 12" (buffer-string)))
    (should-not (string-match-p "Last played" (buffer-string)))
    (should (string-match-p "o Show in Steam" (buffer-string)))
    (should (equal (romacs-steam-tests--args romacs-steam-program) '("steam://rungameid/394360")))
    (romacs-steam-tests--open)
    (should (equal (romacs-steam-tests--args romacs-steam-program)
                   '("steam://rungameid/394360" "steam://nav/games/details/12")))
    (romacs-steam-tests--key "q")
    (should (= (plist-get (romacs-list-row) :id) 12))
    (romacs-steam-tests--key "p")
    (should (= (plist-get (romacs-list-row) :id) 394360))))

(ert-deftest romacs-steam-filter-refresh-and-narrow-rows ()
  (romacs-steam-tests--with-host
    (romacs-steam-tests--scan)
    (romacs-list-render (current-buffer) romacs-steam--games 27)
    (should (string-match-p "Hearts.*Installed\n Παιχνίδι +Cached" (buffer-string)))
    (should (<= (apply #'max (mapcar #'string-width (split-string (buffer-string) "\n"))) 27))
    (romacs-steam-tests--key "n")
    (romacs-steam-tests--reply
     (concat "{\"games\":[{\"appid\":23,\"name\":\"New\",\"installed\":true,\"last_played\":0,\"cover\":null},"
             romacs-steam-tests--installed "," romacs-steam-tests--cached "],\"warnings\":[]}"))
    (romacs-steam-tests--key "g")
    (romacs-steam-tests--wait romacs-steam--request)
    (should (= (plist-get (romacs-list-row) :id) 12))
    (cl-letf (((symbol-function 'romacs-list-read-filter)
               (lambda (_initial show)
                 (funcall show "394360")
                 (should (equal (plist-get (romacs-list-row) :id) 394360))
                 (funcall show "nothing")
                 (should (string-match-p "No matches" (buffer-string)))
                 (funcall show "Παιχνίδι")
                 (should (string-match-p "1/3" (romacs-steam--header)))
                 (should (= (plist-get (romacs-list-row) :id) 12))
                 (funcall show "394360")
                 (should (= (plist-get (romacs-list-row) :id) 394360))
                 (funcall show ""))))
      (romacs-steam-tests--key "/"))
    (should (= (length (romacs-list-shown-rows)) 3))))

(defun romacs-steam-tests--refresh-installed (games)
  "Replace the installed selection with GAMES after a controlled delay."
  (romacs-steam-tests--scan)
  (romacs-steam-tests--key "RET")
  (let ((details (current-buffer)))
    (romacs-steam-tests--key "b")
    (romacs-steam-tests--program romacs-steam-host-program "exec cat")
    (romacs-steam-tests--key "g")
    (should-error (romacs-steam-tests--key "RET") :type 'user-error)
    (process-send-string romacs-steam--request (concat "{\"games\":[" games "],\"warnings\":[]}"))
    (process-send-eof romacs-steam--request)
    (romacs-steam-tests--wait romacs-steam--request)
    (with-current-buffer details
      (should-not (string-match-p "Play via Steam" (buffer-string)))
      (should-error (romacs-steam-open) :type 'user-error))
    (should-not (file-exists-p (concat romacs-steam-program ".args")))))

(ert-deftest romacs-steam-details-expire-on-refresh ()
  (romacs-steam-tests--with-host
    (romacs-steam-tests--refresh-installed (string-replace "true" "false" romacs-steam-tests--installed))
    (romacs-steam-tests--key "RET")
    (should (string-match-p "Show in Steam" (buffer-string))))
  (romacs-steam-tests--with-host
    (romacs-steam-tests--refresh-installed "")
    (should (string-match-p "No games found" (buffer-string)))))

(ert-deftest romacs-steam-cancel-and-reject-late-sentinels ()
  (romacs-steam-tests--with-host
    (romacs-steam-tests--program romacs-steam-host-program "exec cat")
    (romacs-steam)
    (let* ((library (current-buffer)) (old romacs-steam--request) (sentinel (process-sentinel old)))
      (should (process-live-p old))
      (romacs-steam-tests--key "g")
      (should-not (process-live-p old))
      (let ((current romacs-steam--request))
        (funcall sentinel old "finished\n")
        (should (eq current romacs-steam--request))
        (should (process-live-p current))
        (romacs-steam-tests--key "q")
        (should-not (process-live-p current))
        (with-current-buffer library
          (should-not (string-match-p "Reading the Steam library" (buffer-string)))))
      (romacs-steam)
      (let ((current romacs-steam--request))
        (kill-buffer (current-buffer))
        (should-not (process-live-p current))
        (funcall sentinel old "finished\n")))))

(ert-deftest romacs-steam-empty-malformed-and-missing-host ()
  (romacs-steam-tests--with-host
    (setq romacs-steam-root nil)
    (romacs-steam-tests--reply "{\"games\":[],\"warnings\":[\"Missing cache\"]}")
    (romacs-steam-tests--scan)
    (should (equal (romacs-steam-tests--args romacs-steam-host-program) '("library")))
    (should (string-match-p "No games found.*romacs-steam-root" (buffer-string)))
    (should (string-match-p "w warnings" (romacs-steam--header)))
    (should-not (string-match-p "details" (romacs-steam--header)))
    (should-error (romacs-steam-tests--key "RET") :type 'user-error)
    (romacs-steam-tests--reply "bad json")
    (romacs-steam-tests--scan)
    (should (string-match-p "Library unavailable" (buffer-string)))
    (romacs-steam-tests--program romacs-steam-host-program "echo 'Invalid root' >&2\nexit 2")
    (romacs-steam-tests--scan)
    (should (string-match-p "Host exited 2. Invalid root" (buffer-string)))
    (setq romacs-steam-host-program (concat romacs-steam-host-program ".missing"))
    (romacs-steam-tests--key "g")
    (should (string-match-p "g to retry.*romacs-steam-host-program" (buffer-string)))))

(ert-deftest romacs-steam-preserves-other-buffers-and-shows-cached-art ()
  (romacs-steam-tests--with-host
    (let ((cover (concat romacs-steam-host-program ".png"))
          (other (mapcar #'generate-new-buffer '("*Steam*" "*Steam Game*"))))
      (unwind-protect
          (progn
            (dolist (buffer other) (with-current-buffer buffer (insert "unfinished")))
            (with-temp-file cover
              (set-buffer-multibyte nil)
              (insert (base64-decode-string
                       "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")))
            (romacs-steam-tests--reply
             (format "{\"games\":[%s],\"warnings\":[]}"
                     (string-replace "null" (json-serialize cover) romacs-steam-tests--installed)))
            (romacs-steam-tests--scan)
            (romacs-steam-tests--key "RET")
            (let* ((pos (text-property-not-all (point-min) (point-max) 'display nil))
                   (image (cdr (get-text-property pos 'display))))
              (should (equal (plist-get image :file) cover))
              (should (<= (plist-get image :max-width) 460))
              (should (= (plist-get image :max-height) 300)))
            (dolist (buffer other)
              (should (equal "unfinished" (with-current-buffer buffer (buffer-string))))))
        (mapc #'kill-buffer other)))))

(provide 'romacs-steam-tests)
;;; romacs-steam-tests.el ends here
