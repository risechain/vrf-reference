// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "../lib/forge-std/src/Script.sol";
import {DiceGame} from "../src/DiceGame.sol";

contract RequestRandomNumberScript is Script {
    function run() public {
        // Get the DiceGame contract address from environment variable
        address diceGameAddress = vm.envAddress("DICE_GAME_ADDRESS");
        
        // If no address provided, default to a fallback for testing
        if (diceGameAddress == address(0)) {
            console.log("WARNING: No DICE_GAME_ADDRESS provided. Make sure to set this for mainnet.");
            // You should replace this with your deployed contract address
            diceGameAddress = address(0x1af220514e776379F9d076B48054D3A4217BFb72);
        }
        
        console.log("Requesting random number from DiceGame at:", diceGameAddress);
        
        // Create instance of DiceGame
        DiceGame diceGame = DiceGame(diceGameAddress);
        console.log("VRF Address per Dice Game:", address(diceGame.coordinator()));

        // Start broadcasting transaction
        vm.startBroadcast();
        
        // Request random number
        uint256 requestId = diceGame.rollDice();
        
        // Stop broadcasting
        vm.stopBroadcast();
        
        console.log("Random number requested with request ID:", requestId);
        console.log("Monitor your backend to see when this request is fulfilled.");
    }
}
