#!/usr/bin/env bash
# Build the Laravel app `tests/laravel.rs` runs against: Laravel 13, the
# official inertia-laravel adapter and Laravel Reverb, plus the test routes
# in `overlay/`. Then start it (port 8000) and Reverb (port 8080).
#
#   tests/laravel-app/setup.sh <directory>
#
# Prints the environment for the test on its last lines. Needs PHP 8.3+
# (pcntl, sockets, sqlite) and Composer.
set -euo pipefail

app="${1:?usage: setup.sh <directory>}"
here="$(cd "$(dirname "$0")" && pwd)"

if [ ! -f "$app/artisan" ]; then
  composer create-project laravel/laravel:^13 "$app" --no-interaction --prefer-dist --quiet
  (
    cd "$app"
    php artisan install:broadcasting --reverb --without-node --no-interaction >/dev/null
    composer require inertiajs/inertia-laravel:^3.8 --no-interaction --quiet
    php artisan inertia:middleware --no-interaction >/dev/null
  )
fi

cd "$app"
cp -R "$here/overlay/." .

# The encryption master key of private-encrypted- channels.
php -r '
$file = "config/broadcasting.php";
$config = file_get_contents($file);
if (!str_contains($config, "encryption_master_key_base64")) {
    $config = str_replace(
        "\x27app_id\x27 => env(\x27REVERB_APP_ID\x27),\n            \x27options\x27 => [",
        "\x27app_id\x27 => env(\x27REVERB_APP_ID\x27),\n            \x27options\x27 => [\n                \x27encryption_master_key_base64\x27 => env(\x27BROADCAST_ENCRYPTION_KEY\x27),",
        $config,
    );
    file_put_contents($file, $config);
}
'
grep -q encryption_master_key_base64 config/broadcasting.php
grep -q '^BROADCAST_ENCRYPTION_KEY=' .env ||
  echo "BROADCAST_ENCRYPTION_KEY=$(php -r 'echo base64_encode(random_bytes(32));')" >> .env

# The Inertia middleware in the web group, sharing the signed-in user.
php -r '
$file = "bootstrap/app.php";
$app = file_get_contents($file);
if (!str_contains($app, "HandleInertiaRequests")) {
    $app = preg_replace(
        "/->withMiddleware\(function \(Middleware \\\$middleware\): void \{\n\s*\/\/\n\s*\}\)/",
        "->withMiddleware(function (Middleware \$middleware): void {\n        \$middleware->web(append: [\\\\App\\\\Http\\\\Middleware\\\\HandleInertiaRequests::class]);\n    })",
        $app,
    );
    file_put_contents($file, $app);
}
$file = "app/Http/Middleware/HandleInertiaRequests.php";
$middleware = file_get_contents($file);
if (!str_contains($middleware, "\x27auth\x27 =>")) {
    $middleware = str_replace(
        "...parent::share(\$request),",
        "...parent::share(\$request),\n            \x27auth\x27 => [\x27user\x27 => \$request->user()?->only(\x27id\x27, \x27name\x27)],",
        $middleware,
    );
    file_put_contents($file, $middleware);
}
'
grep -q HandleInertiaRequests bootstrap/app.php
grep -q "'auth' =>" app/Http/Middleware/HandleInertiaRequests.php

php artisan cache:clear >/dev/null

nohup php artisan serve --host=127.0.0.1 --port=8000 > storage/logs/serve.log 2>&1 &
nohup php artisan reverb:start --host=127.0.0.1 --port=8080 > storage/logs/reverb.log 2>&1 &
for _ in $(seq 1 50); do
  curl -sf http://127.0.0.1:8000/up >/dev/null && break
  sleep 0.2
done
curl -sf http://127.0.0.1:8000/up >/dev/null

key="$(grep '^REVERB_APP_KEY=' .env | cut -d= -f2)"
echo "LARAVEL_TEST_APP=http://127.0.0.1:8000"
echo "REVERB_TEST_WS=ws://127.0.0.1:8080"
echo "REVERB_TEST_KEY=$key"
