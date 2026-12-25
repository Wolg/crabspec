<?php

// RealWorld's error texts, for the rules its API uses; the rest are Laravel's own.
return [
    'required' => "can't be blank",
    'email' => 'is invalid',
    'unique' => 'has already been taken',
    'string' => 'is invalid',
    'array' => 'is invalid',
    'present' => "can't be blank",
    'min' => ['string' => 'is too short (minimum is :min characters)'],
    'max' => ['string' => 'is too long (maximum is :max characters)'],
];
