`timescale 1ns / 1ns
module Watchdog (
    input wire sclk,
    input wire kick,
    output wire expired
);
    /* verilator lint_off SYNCASYNCNET */
    reg [1:0] idle;
    initial idle = 2'd0;
    always @(posedge sclk) begin
        idle <= kick ? 2'd0 : idle + 2'd1;
    end
    assign expired = ~(idle == 2'd3);
    /* verilator lint_on SYNCASYNCNET */
endmodule
