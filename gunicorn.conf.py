bind = "0.0.0.0:8000"   # every stack app listens on 8000 in its own container
worker_class = "gthread"
# One worker: it runs the background fetch loop, and two would fetch twice.
workers = 1
threads = 4
# A fresh worker about once a day: the one worker grew to ~390 MB over 11 days,
# most of it untouched and sitting in swap. Healthchecks count (one every 30 s),
# so this is roughly a day; the fetch loop starts again in the new worker.
max_requests = 3000
max_requests_jitter = 300
timeout = 120
accesslog = "-"
errorlog = "-"
proc_name = "situation"
