// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "../lib/forge-std/src/Script.sol";
import {VRFCoordinatorV2} from "../src/VRFCoordinatorV2.sol";
import {DiceGame} from "../src/DiceGame.sol";

contract VRFCoordinatorScript is Script {
    VRFCoordinatorV2 public coordinator;
    DiceGame public diceGame;

    function setUp() public {}

    function run() public {
        // Get the backend address from environment or use a default for testing
        address backendAddress = 0x6892850197B4e69514Fd6196477B763570ab23F5;
        
        // Get the private key for signing
        uint256 privateKey = vm.envUint("PRIVATE_KEY");
        
        // Derive the public key from private key and calculate its hash
        address signerAddress = vm.addr(privateKey);
        bytes32 backendPubKeyHash = keccak256(abi.encodePacked(signerAddress));
        
        console.log("Deploying VRF Coordinator with backend:", backendAddress);
        console.log("Backend signer public key hash:", vm.toString(backendPubKeyHash));
        
        vm.startBroadcast();

        // Deploy the V2 implementation
        coordinator = new VRFCoordinatorV2();
        
        // Manually initialize the coordinator storage
        bytes32 ownerSlot = keccak256(abi.encode("vrf.storage.owner"));
        bytes32 backendSlot = keccak256(abi.encode("vrf.storage.backend"));
        bytes32 backendPubKeyHashSlot = keccak256(abi.encode("vrf.storage.backendPubKeyHash"));
        
        address deployer = vm.addr(vm.envUint("PRIVATE_KEY"));
        vm.store(address(coordinator), ownerSlot, bytes32(uint256(uint160(deployer))));
        vm.store(address(coordinator), backendSlot, bytes32(uint256(uint160(backendAddress))));
        vm.store(address(coordinator), backendPubKeyHashSlot, backendPubKeyHash);
        diceGame = new DiceGame(address(coordinator));

        console.log("Deployed VRF Coordinator at:", address(coordinator));
        console.log("Deployed DiceGame at:", address(diceGame));
        
        vm.stopBroadcast();
    }
}
