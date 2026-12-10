// delay::<1, u<5>, Rd>  (<std>/root.wire)
`timescale 1ns / 1ns
module delay__N_1__T_u5__D_Rd (
    /* verilator lint_off SYNCASYNCNET */
    input wire rclk,
    input wire [4:0] x,
    output wire [4:0] y
);
    reg [4:0] stages;
    always @(posedge rclk) begin
        stages <= x;
    end
    assign y = stages;
    /* verilator lint_on SYNCASYNCNET */
endmodule
