<?php

namespace App\Events;

use Illuminate\Broadcasting\Channel;
use Illuminate\Contracts\Broadcasting\ShouldBroadcastNow;

class Ping implements ShouldBroadcastNow
{
    public function __construct(public Channel $channel, public array $payload) {}

    public function broadcastOn(): Channel
    {
        return $this->channel;
    }

    public function broadcastWith(): array
    {
        return $this->payload;
    }
}
