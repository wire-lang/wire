`timescale 1ns / 1ns
module Sync2 (
    input wire fclk,
    input wire frst,
    input wire a,
    output wire y
);
    reg s1;
    initial s1 = 1'd0;
    reg s2;
    initial s2 = 1'd0;
    wire _t1 = s2;
    always @(posedge fclk) begin
        if (frst) begin
            s1 <= 1'd0;
            s2 <= 1'd0;
        end else begin
            s1 <= a;
            s2 <= s1;
        end
    end
    assign y = _t1;
endmodule
