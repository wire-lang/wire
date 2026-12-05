`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire fclk,
    input wire frst,
    input wire a,
    output wire x,
    output wire y
);
    reg slow;
    initial slow = 1'd0;
    wire _t1 = slow;
    wire _t5;
    wire _t2 = _t5;
    wire _t4 = slow;
    always @(posedge clk) begin
        if (rst) begin
            slow <= 1'd0;
        end else begin
            slow <= a;
        end
    end
    Sync2 _i0 (.fclk(fclk), .frst(frst), .a(_t4), .y(_t5));
    assign x = _t1;
    assign y = _t2;
endmodule
