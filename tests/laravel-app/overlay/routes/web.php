<?php

use App\Events\Ping;
use App\Models\User;
use Illuminate\Broadcasting\Channel;
use Illuminate\Broadcasting\PresenceChannel;
use Illuminate\Broadcasting\PrivateChannel;
use Illuminate\Broadcasting\EncryptedPrivateChannel;
use Illuminate\Support\Facades\Auth;
use Illuminate\Support\Facades\Route;

// Test-only routes for inertia-gpui's Reverb check.
Route::get('/dev/login/{name}', function (string $name) {
    $user = User::firstOrCreate(
        ['email' => "$name@example.test"],
        ['name' => ucfirst($name), 'password' => bcrypt('secret')],
    );
    Auth::login($user);

    return ['id' => $user->id];
});

Route::get('/dev/fire/{kind}', function (string $kind) {
    $channel = match ($kind) {
        'public' => new Channel('news'),
        'private' => new PrivateChannel('orders.1'),
        'presence' => new PresenceChannel('room'),
        'encrypted' => new EncryptedPrivateChannel('secrets'),
    };
    broadcast(new Ping($channel, ['kind' => $kind, 'secret' => 'FR76 1234', 'big' => 9007199254740993]));

    return ['fired' => $kind];
});

// Inertia pages for inertia-gpui's protocol check.
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Cache;
use Inertia\Inertia;

Route::get('/orders/1', function () {
    return Inertia::render('Orders/Show', [
        'order' => Inertia::live(
            fn () => ['id' => 1, 'status' => Cache::get('order-status', 'pending')],
            on: 'OrderUpdated',
            channel: new PrivateChannel('orders.1'),
        ),
        'stats' => Inertia::defer(fn () => ['count' => 3]),
        'tracking' => 9007199254740993,
    ])->preserveBigIntegers();
})->middleware('auth');

Route::post('/orders/1/ship', function (Request $request) {
    $request->validate(['note' => 'required|min:3']);
    Cache::put('order-status', 'shipped');
    broadcast(new class(new PrivateChannel('orders.1'), ['status' => 'shipped']) extends Ping {
        public function broadcastAs(): string { return 'OrderUpdated'; }
    });

    return Inertia::flash('message', 'Shipped')->back();
})->middleware('auth');

Route::get('/vault', function () {
    Inertia::encryptHistory();

    return Inertia::render('Vault', ['iban' => 'FR76 1234']);
})->middleware('auth');

Route::post('/logout', function () {
    Auth::logout();
    Inertia::clearHistory();

    return redirect('/goodbye');
});

Route::get('/goodbye', fn () => Inertia::render('Goodbye'));
Route::get('/login', fn () => Inertia::render('Login'))->name('login');
