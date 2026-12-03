<?php

use Illuminate\Support\Facades\Broadcast;

Broadcast::channel('orders.{id}', fn ($user, $id) => $user !== null);
Broadcast::channel('room', fn ($user) => ['id' => $user->id, 'name' => $user->name]);
Broadcast::channel('secrets', fn ($user) => $user !== null);
Broadcast::channel('forbidden', fn ($user) => false);
