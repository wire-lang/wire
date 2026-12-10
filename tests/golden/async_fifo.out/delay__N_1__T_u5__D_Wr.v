// delay::<1, u<5>, Wr>  (<std>/root.wire)
`timescale 1ns / 1ns
module delay__N_1__T_u5__D_Wr (
    /* verilator lint_off SYNCASYNCNET */
    input wire wclk,
    input wire [4:0] x,
    output wire [4:0] y
);
    reg [4:0] stages;
    always @(posedge wclk) begin
        stages <= x;
    end
    assign y = stages;
    /* verilator lint_on SYNCASYNCNET */
endmodule
