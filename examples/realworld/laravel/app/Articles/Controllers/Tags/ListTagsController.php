<?php

declare(strict_types=1);

namespace App\Articles\Controllers\Tags;

use App\Articles\Models\Tag;
use Illuminate\Http\JsonResponse;

class ListTagsController
{
    public function list(): JsonResponse
    {
        return response()->json([
            'tags' => Tag::query()->distinct()->orderBy('title')->pluck('title')->values(),
        ]);
    }
}
